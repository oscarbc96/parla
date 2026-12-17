//! Rich text rendering: [`build_nodes`] resolves a [`RichText`] against the
//! session (member names, dates, provider links) into a plain, testable
//! [`Node`] tree; [`render_rich_text`] turns that tree into GPUI elements.
//! Code is monospace with the snippet syntax colours; links go through [`open_link`].

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use domain::{
    Block, Broadcast, ContextItem, ConversationId, ImageRef, Inline, ListStyle, MessageId,
    RichText, Style, UserId,
};
use gpui::{
    AnyElement, App, FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveText, IntoElement,
    SharedString, StrikethroughStyle, StyledText, UnderlineStyle, Window, div, prelude::*, px,
    relative,
};
use i18n::Localizer;
use jiff::{Timestamp, tz::TimeZone};
use settings::Clock;
use themes::Theme;
use themes::{color, parla_tokens};

use crate::call_card::{CallAction, CallNode, call_node, render_call};
use crate::links::{LinkAction, open_link};
use crate::timeline::TimelineSource;

/// Colours the renderer needs, resolved once per frame from the theme.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RichColors {
    pub text: Hsla,
    pub muted: Hsla,
    pub link: Hsla,
    pub code_bg: Hsla,
    pub code_text: Hsla,
    pub code_border: Hsla,
    pub border: Hsla,
    /// Background of an @mention chip (`mention.bg`).
    pub mention_bg: Hsla,
    /// Text of an @mention chip (`mention.text`).
    pub mention_text: Hsla,
    /// Raised ground of cards (`surface_background`).
    pub raised: Hsla,
    /// Live and join marks (`status.success`).
    pub success: Hsla,
    /// Readable text on a `success` fill (`text_on_accent`).
    pub on_success: Hsla,
    /// The soft success ground of a live call card's tile, pill and glow
    /// (`success.soft`).
    pub success_soft: Hsla,
    /// Quiet text such as an ended call's status (`text_subtle`).
    pub subtle: Hsla,
    /// Syntax colours of code blocks (`code.keyword` ... `code.type`).
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_function: Hsla,
    pub code_comment: Hsla,
    pub code_number: Hsla,
    pub code_type: Hsla,
    /// The accent fill of a primary button (`element.background`).
    pub accent: Hsla,
    /// The border of an unticked check box (`border.control`, 3:1).
    pub border_control: Hsla,
    /// Readable text and icons on an `accent` fill (`text_on_accent`).
    pub on_accent: Hsla,
    /// The fill of a danger button (`status.error`).
    pub danger: Hsla,
    /// Text on a `danger` fill (`danger_text`).
    pub on_danger: Hsla,
}

impl RichColors {
    pub fn from_theme(theme: &Theme) -> Self {
        let c = theme.colors();
        let t = parla_tokens(theme);
        Self {
            text: c.text,
            muted: c.text_muted,
            link: c.text_accent,
            code_bg: t.bg_sunken,
            code_text: t.code_text,
            code_border: t.code_border,
            border: c.border,
            mention_bg: t.mention_background,
            mention_text: t.mention_text,
            raised: c.surface_background,
            success: theme.status().success,
            // Borrows `text_on_accent`: it is white on the accent fill, and both built-in themes keep the success green dark enough for it to read.
            on_success: c.text_on_accent,
            subtle: t.text_subtle,
            code_keyword: t.code_keyword,
            code_string: t.code_string,
            code_function: t.code_function,
            code_comment: t.code_comment,
            code_number: t.code_number,
            code_type: t.code_type,
            accent: c.element_background,
            success_soft: t.success_soft,
            border_control: t.border_control,
            on_accent: c.text_on_accent,
            danger: theme.status().error,
            on_danger: t.danger_text,
        }
    }

    /// This set composited at `strength` over `ground`, opaque: how main's
    /// group opacity drew a dimmed row. A pending row's inherited text colour
    /// does not reach the colours the rich text sets itself (links, mentions,
    /// code chips, card text), so they fade here in one paint each.
    pub fn faded(self, strength: f32, ground: Hsla) -> Self {
        let fade = |colour: Hsla| color::faded(colour, ground, strength);
        Self {
            text: fade(self.text),
            muted: fade(self.muted),
            link: fade(self.link),
            code_bg: fade(self.code_bg),
            code_text: fade(self.code_text),
            code_border: fade(self.code_border),
            border: fade(self.border),
            mention_bg: fade(self.mention_bg),
            mention_text: fade(self.mention_text),
            raised: fade(self.raised),
            success: fade(self.success),
            on_success: fade(self.on_success),
            success_soft: fade(self.success_soft),
            subtle: fade(self.subtle),
            code_keyword: fade(self.code_keyword),
            code_string: fade(self.code_string),
            code_function: fade(self.code_function),
            code_comment: fade(self.code_comment),
            code_number: fade(self.code_number),
            code_type: fade(self.code_type),
            accent: fade(self.accent),
            border_control: fade(self.border_control),
            on_accent: fade(self.on_accent),
            danger: fade(self.danger),
            on_danger: fade(self.on_danger),
        }
    }
}

pub type OpenConversation = Rc<dyn Fn(ConversationId, &mut Window, &mut App)>;
/// Called with the user of a clicked `@mention`.
pub type OpenUser = Rc<dyn Fn(UserId, &mut Window, &mut App)>;
/// Called with the id of the user group of a clicked group mention.
pub type OpenGroup = Rc<dyn Fn(Arc<str>, &mut Window, &mut App)>;
pub type OpenUrl = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// What the user did to an app's control in a message.
#[derive(Clone, Debug)]
pub struct ControlPress {
    pub message: MessageId,
    pub control: Arc<domain::ControlRef>,
    pub input: domain::ControlInput,
}

/// Called when an app control is pressed or changed.
pub type OnControl = Rc<dyn Fn(ControlPress, &mut Window, &mut App)>;

/// Opens a vetted external URL through the host's handler, else the app.
fn open_external(url: String, handler: &Option<OpenUrl>, window: &mut Window, app: &mut App) {
    match handler {
        Some(f) => f(url, window, app),
        None => app.open_url(&url),
    }
}

/// [`open_link`]s `url` and, when it may leave the app, [`open_external`]s it.
pub(crate) fn open_link_external(
    url: &str,
    handler: &Option<OpenUrl>,
    window: &mut Window,
    app: &mut App,
) {
    if let LinkAction::OpenExternal(u) = open_link(url) {
        open_external(u, handler, window, app);
    }
}

pub type ImageHook<'a> = &'a dyn Fn(&ImageRef, &str) -> AnyElement;

/// Code font family until the code font setting sets another ([`RichTextCx::code_font`]).
pub const DEFAULT_CODE_FONT: &str = "JetBrains Mono";

/// Hair spaces inside an inline code span. A text highlight paints only the
/// glyphs its range covers, so these give the chip small horizontal padding.
const CODE_PAD: &str = "\u{2009}";

pub struct RichTextCx<'a> {
    pub source: &'a dyn TimelineSource,
    /// The message being rendered, for provider links.
    pub message: Option<MessageId>,
    pub tz: TimeZone,
    pub clock: Clock,
    pub colors: RichColors,
    /// Active language, for dates and the few strings the renderer owns.
    pub localizer: Arc<Localizer>,
    pub code_font: SharedString,
    /// Distinguishes element ids of different messages (see [`element_key`]).
    pub id: usize,
    pub on_open_conversation: Option<OpenConversation>,
    pub on_open_user: Option<OpenUser>,
    pub on_open_group: Option<OpenGroup>,
    pub on_open_url: Option<OpenUrl>,
    /// Renders images (media pipeline); alt text is shown without it.
    pub image: Option<ImageHook<'a>>,
    /// Renders a custom emoji image inline; the alt text is the shortcode.
    pub emoji: Option<ImageHook<'a>>,
    /// Called with the conversation when a live call card's Join is clicked.
    pub on_join_live_call: Option<OpenConversation>,
    /// Called when an app control is pressed; without it, or with
    /// `controls_enabled` off, app controls are drawn disabled.
    pub on_control: Option<OnControl>,
    /// The provider lets the user press app controls
    /// (`Capabilities::interactive_controls`).
    pub controls_enabled: bool,
    /// Text appended inline to the last text run, in the subtle colour (an
    /// edited message's "(edited)" mark).
    pub suffix: Option<&'a str>,
    /// Links a plugin preview already shows: a card whose title links to
    /// one of them is not drawn, so the same link is not previewed twice.
    pub replaced_cards: &'a [SharedString],
    /// The conversation's previews are collapsed: the provider's cards and
    /// rich-text images are not drawn (see [`has_previews`]).
    pub hide_cards: bool,
    /// The message's highlighted code blocks, when its parse is cached;
    /// without it each build highlights them again.
    pub code: Option<&'a CodeHighlights>,
}

impl<'a> RichTextCx<'a> {
    pub fn new(
        source: &'a dyn TimelineSource,
        colors: RichColors,
        localizer: Arc<Localizer>,
        tz: TimeZone,
    ) -> Self {
        Self {
            source,
            message: None,
            tz,
            clock: Clock::H24,
            colors,
            localizer,
            code_font: DEFAULT_CODE_FONT.into(),
            id: 0,
            on_open_conversation: None,
            on_open_user: None,
            on_open_group: None,
            on_open_url: None,
            image: None,
            emoji: None,
            on_join_live_call: None,
            on_control: None,
            controls_enabled: false,
            suffix: None,
            replaced_cards: &[],
            hide_cards: false,
            code: None,
        }
    }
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
    fn push(&mut self, s: &str, style: Style, role: Option<Role>) {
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
}

/// The syntax spans of one code line: byte ranges and their class.
pub type SyntaxSpans = Vec<(std::ops::Range<usize>, crate::snippet_highlight::Class)>;

/// A fenced or inline code block: its lines and the syntax spans of each,
/// highlighted once when the message is parsed (never per frame).
#[derive(Clone, Debug, PartialEq)]
pub struct CodeBlock {
    /// Each line (an empty one as a space, so it keeps its height) and its
    /// syntax spans.
    pub lines: Arc<[(SharedString, SyntaxSpans)]>,
}

/// The highlighted code blocks of one parsed message, kept beside its parse
/// in [`crate::RenderCache`] so a repaint does not highlight them again. It
/// holds at most one entry per code block of that parse and is dropped with
/// it.
#[derive(Default)]
pub struct CodeHighlights {
    blocks: RefCell<Vec<Highlighted>>,
}

struct Highlighted {
    text: Arc<str>,
    lang: Option<Arc<str>>,
    block: CodeBlock,
}

impl CodeHighlights {
    /// The block of `text` (matched by identity) in `lang`, highlighted once.
    fn get_or_build(&self, lang: &Option<Arc<str>>, text: &Arc<str>) -> CodeBlock {
        let mut blocks = self.blocks.borrow_mut();
        if let Some(hit) = blocks
            .iter()
            .find(|h| Arc::ptr_eq(&h.text, text) && h.lang == *lang)
        {
            return hit.block.clone();
        }
        let block = code_block(lang.as_deref(), text);
        blocks.push(Highlighted {
            text: text.clone(),
            lang: lang.clone(),
            block: block.clone(),
        });
        block
    }
}

/// One control of an [`Node::Actions`] row.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlNode {
    pub label: String,
    pub kind: domain::ControlKind,
    pub style: domain::ControlStyle,
    pub options: Vec<domain::ControlOption>,
    pub initial: Option<Arc<str>>,
    pub action: Option<Arc<domain::ControlRef>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(TextNode),
    /// The title line of a link unfurl or attachment card.
    CardTitle(TextNode),
    Heading(TextNode),
    Code(CodeBlock),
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
    /// An app's controls plus a link to the same message in the provider. A
    /// control with an action is live when `interactive`, else drawn disabled.
    Actions {
        controls: Vec<ControlNode>,
        interactive: bool,
        open_label: String,
        open_url: Option<String>,
    },
    /// A card's fields, a label over its value in a two-column grid.
    Fields(Vec<(TextNode, TextNode)>),
    Table {
        header: bool,
        rows: Vec<Vec<TextNode>>,
    },
    Card {
        color: Option<u32>,
        children: Vec<Node>,
    },
    /// A live call or third-party call card.
    Call(CallNode),
    Fallback(String),
}

pub(crate) fn mention_name(cx: &RichTextCx, id: &domain::UserId, label: Option<&str>) -> String {
    cx.source
        .member(id)
        .and_then(crate::sidebar::best_name)
        .map(|n| n.to_string())
        .or_else(|| label.filter(|l| !l.is_empty()).map(str::to_string))
        .unwrap_or_else(|| t!(cx.localizer, "author-unknown").into_owned())
}

fn format_date(unix: i64, fallback: &str, cx: &RichTextCx) -> String {
    let Ok(t) = Timestamp::from_second(unix) else {
        return fallback.to_string();
    };
    cx.localizer
        .date_time(t, &cx.tz, crate::message_row::hour_cycle(cx.clock))
}

fn text_node(items: &[Inline], cx: &RichTextCx) -> TextNode {
    let mut out = TextNode::default();
    let plain = Style::default();
    let custom_images = cx.emoji.is_some();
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
                    let image = custom_images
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

thread_local! {
    static CODE_BLOCK_BUILDS: Cell<usize> = const { Cell::new(0) };
}

/// Code blocks highlighted so far on this thread; a repaint of unchanged
/// messages adds none.
#[doc(hidden)]
pub fn code_block_builds() -> usize {
    CODE_BLOCK_BUILDS.with(Cell::get)
}

/// A code block's lines with their syntax spans. The language comes from the
/// fence when known, else from the text's first lines (the board's inline `pre`
/// is highlighted too).
fn code_block(lang: Option<&str>, text: &str) -> CodeBlock {
    CODE_BLOCK_BUILDS.with(|n| n.set(n.get() + 1));
    let language = match lang {
        Some(id) => crate::snippet::language_by_id(id),
        None => Some(crate::snippet::detect_language(text)),
    };
    CodeBlock {
        lines: text
            .lines()
            .map(|line| {
                let spans = language
                    .map_or_else(Vec::new, |l| crate::snippet_highlight::highlight(l, line));
                let shown = if line.is_empty() { " " } else { line };
                (SharedString::from(shown.to_string()), spans)
            })
            .collect(),
    }
}

fn card_node(c: &domain::Card, cx: &RichTextCx) -> Node {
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

fn image_node(source: &ImageRef, alt: &str) -> Node {
    Node::Image {
        source: source.clone(),
        alt: alt.to_string(),
    }
}

fn block_node(b: &Block, cx: &RichTextCx) -> Node {
    match b {
        Block::Paragraph(i) => Node::Text(text_node(i, cx)),
        Block::Heading(i) => Node::Heading(text_node(i, cx)),
        Block::Quote(bs) => Node::Quote(bs.iter().map(|b| block_node(b, cx)).collect()),
        Block::Code { lang, text } => Node::Code(match cx.code {
            Some(cache) => cache.get_or_build(lang, text),
            None => code_block(lang.as_deref(), text),
        }),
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
        Block::Actions(controls) => Node::Actions {
            controls: controls
                .iter()
                .map(|c| ControlNode {
                    label: c.label.to_string(),
                    kind: c.kind,
                    style: c.style,
                    options: c.options.clone(),
                    initial: c.initial.clone(),
                    action: c.action.clone(),
                })
                .collect(),
            interactive: cx.controls_enabled && cx.on_control.is_some() && cx.message.is_some(),
            open_label: t!(
                cx.localizer,
                "rich-open-in",
                provider = cx.source.provider_name()
            )
            .into_owned(),
            open_url: cx.message.as_ref().and_then(|id| cx.source.web_url(id)),
        },
        Block::Table { header, rows } => Node::Table {
            header: *header,
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| text_node(c, cx)).collect())
                .collect(),
        },
        Block::Card(c) => card_node(c, cx),
        Block::Call(c) => Node::Call(call_node(c, cx)),
        Block::Unsupported { fallback } => Node::Fallback(fallback.to_string()),
    }
}

/// Resolves `rt` against the session into a [`Node`] tree.
pub fn build_nodes(rt: &RichText, cx: &RichTextCx) -> Vec<Node> {
    rt.blocks
        .iter()
        .filter(|b| !(cx.hide_cards && is_preview_block(b)))
        .filter(|b| !card_is_replaced(b, cx.replaced_cards))
        .map(|b| block_node(b, cx))
        .collect()
}

/// A block that collapsing previews hides: a link card or an image.
fn is_preview_block(block: &Block) -> bool {
    matches!(block, Block::Card(_) | Block::Image { .. })
}

/// Whether `rt` has blocks that collapsed previews hide (the "Show previews"
/// row is offered only then).
pub fn has_previews(rt: &RichText) -> bool {
    rt.blocks.iter().any(is_preview_block)
}

/// Whether `block` is a link card for one of `urls` (compared without a
/// trailing `/`).
fn card_is_replaced(block: &Block, urls: &[SharedString]) -> bool {
    if urls.is_empty() {
        return false;
    }
    let Block::Card(card) = block else {
        return false;
    };
    let Some(Inline::Link { url, .. }) = &card.title else {
        return false;
    };
    let same = |a: &str, b: &str| a.trim_end_matches('/') == b.trim_end_matches('/');
    urls.iter().any(|u| same(u, url))
}

/// Builds the element tree of `rt`.
pub fn render_rich_text(rt: &RichText, cx: &RichTextCx) -> AnyElement {
    let mut nodes = build_nodes(rt, cx);
    if let Some(suffix) = cx.suffix {
        append_inline_suffix(&mut nodes, suffix);
    }
    let ids = Cell::new(0usize);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .children(nodes.iter().map(|n| render_node(n, cx, &ids)))
        .into_any_element()
}

/// Appends `suffix` to the last text run inline, in [`RichTextCx::colors`]'
/// subtle colour; when the last node is not text it gets a line of its own.
/// Edited messages are rare, so the copy is not on the row hot path.
pub(crate) fn append_inline_suffix(nodes: &mut Vec<Node>, suffix: &str) {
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

#[derive(Clone)]
enum Target {
    Url(Arc<str>),
    Conversation(ConversationId),
    User(UserId),
    Group(Arc<str>),
}

/// A key for element ids that follows the message, not its row: ids derived
/// from a row index shift when older messages are prepended, and GPUI would
/// attach hover and click state to the wrong row.
pub(crate) fn element_key(id: &domain::MessageId) -> usize {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish() as usize
}

fn next_id(cx: &RichTextCx, ids: &Cell<usize>) -> (&'static str, usize) {
    let n = ids.get();
    ids.set(n + 1);
    ("rich-text", cx.id.wrapping_mul(4096).wrapping_add(n))
}

/// The highlight of one span: its role plus its bold, italic, strike and underline.
pub fn highlight(span: &Span, cx: &RichTextCx) -> HighlightStyle {
    let mut h = role_highlight(span.role.as_ref(), &cx.colors);
    if span.style.bold {
        h.font_weight = Some(FontWeight::BOLD);
    }
    if span.style.italic {
        h.font_style = Some(FontStyle::Italic);
    }
    if span.style.strike {
        h.strikethrough = Some(StrikethroughStyle {
            thickness: px(1.0),
            color: None,
        });
    }
    if span.style.underline && h.underline.is_none() {
        // The text colour; a link keeps the one underline it already has.
        h.underline = Some(UnderlineStyle {
            thickness: px(1.0),
            color: None,
            wavy: false,
        });
    }
    h
}

/// The colours and weight a span's role gives it: links carry the link colour,
/// mentions the mention chip (every mention, the user's own or not), code the
/// sunken ground.
pub fn role_highlight(role: Option<&Role>, colors: &RichColors) -> HighlightStyle {
    let mut h = HighlightStyle::default();
    match role {
        Some(Role::Code) => {
            h.background_color = Some(colors.code_bg);
            h.color = Some(colors.code_text);
        }
        Some(Role::Link(_)) => {
            h.color = Some(colors.link);
            h.underline = Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(colors.link),
                wavy: false,
            });
        }
        Some(Role::Mention { .. } | Role::Group { .. }) => {
            h.color = Some(colors.mention_text);
            h.font_weight = Some(FontWeight::SEMIBOLD);
            h.background_color = Some(colors.mention_bg);
        }
        Some(Role::Conversation(_)) => h.color = Some(colors.link),
        Some(Role::CustomEmoji(_)) => {}
        Some(Role::Subtle) => h.color = Some(colors.subtle),
        None => {}
    }
    h
}

/// Splits `t` around custom emoji spans: text runs and emoji images in a wrapping row.
fn with_emoji(t: &TextNode, hook: ImageHook, cx: &RichTextCx, ids: &Cell<usize>) -> AnyElement {
    let mut row = div().flex().flex_wrap().items_center();
    let mut at = 0;
    let run = |from: usize, to: usize, cx: &RichTextCx, ids: &Cell<usize>| {
        let mut part = TextNode {
            text: t.text[from..to].to_string(),
            spans: Vec::new(),
        };
        for s in &t.spans {
            if s.range.start >= from && s.range.end <= to {
                part.spans.push(Span {
                    range: s.range.start - from..s.range.end - from,
                    ..s.clone()
                });
            }
        }
        text_element(&part, cx, ids)
    };
    for s in &t.spans {
        let Some(Role::CustomEmoji(image)) = &s.role else {
            continue;
        };
        if at < s.range.start {
            row = row.child(run(at, s.range.start, cx, ids));
        }
        let shortcode = t.text[s.range.clone()].trim_matches(':');
        row = row.child(hook(image, shortcode));
        at = s.range.end;
    }
    if at < t.text.len() {
        row = row.child(run(at, t.text.len(), cx, ids));
    }
    row.into_any_element()
}

/// A run of non-space characters longer than this gets break opportunities.
const LONG_TOKEN: usize = 24;
/// Characters between inserted break opportunities inside a long token.
const BREAK_EVERY: usize = 8;
const ZWSP: char = '\u{200b}';

/// Calls `f` with each byte offset of `text` before which a break goes, in
/// order, and returns how many there were. Allocates nothing.
fn break_points(text: &str, mut f: impl FnMut(usize)) -> usize {
    let mut count = 0;
    let mut flush = |start: usize, len: usize, end: usize| {
        if len > LONG_TOKEN {
            for (i, _) in text[start..end]
                .char_indices()
                .skip(BREAK_EVERY)
                .step_by(BREAK_EVERY)
            {
                f(start + i);
                count += 1;
            }
        }
    };
    // Start byte and length in characters of the current non-space run.
    let mut start = 0;
    let mut len = 0;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() || c == ZWSP {
            flush(start, len, i);
            len = 0;
        } else {
            if len == 0 {
                start = i;
            }
            len += 1;
        }
    }
    flush(start, len, text.len());
    count
}

/// Layout only wraps at word boundaries, so an unbroken token (a hash, a long
/// URL) wider than the column would run off its edge. Inserts a zero-width
/// space every few characters of any token longer than [`LONG_TOKEN`]; spans
/// keep covering the same characters. Text without such a token is returned
/// borrowed, without a copy.
pub fn break_long_tokens(t: &TextNode) -> Cow<'_, TextNode> {
    // Counts first, so text without a long token allocates nothing and the
    // offsets fit one exact allocation (this runs on every render).
    let count = break_points(&t.text, |_| {});
    if count == 0 {
        return Cow::Borrowed(t);
    }
    // Byte offsets (in the old text) before which a break is inserted.
    let mut at: Vec<usize> = Vec::with_capacity(count);
    break_points(&t.text, |i| at.push(i));
    let mut text = String::with_capacity(t.text.len() + at.len() * ZWSP.len_utf8());
    let mut prev = 0;
    for &i in &at {
        text.push_str(&t.text[prev..i]);
        text.push(ZWSP);
        prev = i;
    }
    text.push_str(&t.text[prev..]);
    let z = ZWSP.len_utf8();
    // A start lands after a break inserted at it, an end before one.
    let start = |o: usize| o + z * at.partition_point(|&i| i <= o);
    let end = |o: usize| o + z * at.partition_point(|&i| i < o);
    let spans = t
        .spans
        .iter()
        .map(|s| Span {
            range: start(s.range.start)..end(s.range.end),
            ..s.clone()
        })
        .collect();
    Cow::Owned(TextNode { text, spans })
}

fn text_element(t: &TextNode, cx: &RichTextCx, ids: &Cell<usize>) -> AnyElement {
    if t.text.is_empty() {
        return div().into_any_element();
    }
    if let Some(hook) = cx.emoji
        && t.spans
            .iter()
            .any(|s| matches!(s.role, Some(Role::CustomEmoji(_))))
    {
        return with_emoji(t, hook, cx, ids);
    }
    let broken = break_long_tokens(t);
    let t = &*broken;
    let highlights: Vec<_> = t
        .spans
        .iter()
        .map(|s| (s.range.clone(), highlight(s, cx)))
        .collect();
    let code: Vec<_> = t
        .spans
        .iter()
        .filter(|s| s.role == Some(Role::Code))
        .map(|s| (s.range.clone(), cx.code_font.clone()))
        .collect();
    let mut ranges = Vec::new();
    let mut targets = Vec::new();
    for s in &t.spans {
        match &s.role {
            Some(Role::Link(u)) => {
                ranges.push(s.range.clone());
                targets.push(Target::Url(u.clone()));
            }
            Some(Role::Conversation(c)) => {
                ranges.push(s.range.clone());
                targets.push(Target::Conversation(c.clone()));
            }
            Some(Role::Mention { user: Some(u), .. }) => {
                ranges.push(s.range.clone());
                targets.push(Target::User(u.clone()));
            }
            Some(Role::Group { id, .. }) => {
                ranges.push(s.range.clone());
                targets.push(Target::Group(id.clone()));
            }
            _ => {}
        }
    }
    // Moves the text when tokens were broken; copies it only otherwise.
    let text = match broken {
        Cow::Owned(n) => n.text,
        Cow::Borrowed(b) => b.text.clone(),
    };
    let styled = StyledText::new(text)
        .with_highlights(highlights)
        .with_font_family_overrides(code);
    if ranges.is_empty() {
        return styled.into_any_element();
    }
    let open = cx.on_open_conversation.clone();
    let open_user = cx.on_open_user.clone();
    let open_group = cx.on_open_group.clone();
    let open_url = cx.on_open_url.clone();
    let text =
        InteractiveText::new(next_id(cx, ids), styled).on_click(ranges, move |ix, window, app| {
            match &targets[ix] {
                Target::Url(u) => open_link_external(u, &open_url, window, app),
                Target::Conversation(c) => {
                    if let Some(f) = &open {
                        f(c.clone(), window, app);
                    }
                }
                Target::User(u) => {
                    if let Some(f) = &open_user {
                        f(u.clone(), window, app);
                    }
                }
                Target::Group(g) => {
                    if let Some(f) = &open_group {
                        f(g.clone(), window, app);
                    }
                }
            }
        });
    // `InteractiveText` sets the pointing-hand cursor over clickable ranges.
    div().relative().child(text).into_any_element()
}

/// One line of a code block: its text with the syntax spans coloured.
fn syntax_line(
    text: &SharedString,
    spans: &[(std::ops::Range<usize>, crate::snippet_highlight::Class)],
    c: &RichColors,
) -> StyledText {
    use crate::snippet_highlight::Class;
    StyledText::new(text.clone()).with_highlights(spans.iter().map(|(r, k)| {
        let color = match k {
            Class::Keyword => c.code_keyword,
            Class::String => c.code_string,
            Class::Function => c.code_function,
            Class::Comment => c.code_comment,
            Class::Number => c.code_number,
            Class::Type => c.code_type,
        };
        (
            r.clone(),
            gpui::HighlightStyle {
                color: Some(color),
                font_style: (*k == Class::Comment).then_some(gpui::FontStyle::Italic),
                ..Default::default()
            },
        )
    }))
}

/// One read-only checklist item: a check box (filled with the accent and a
/// check mark when done, so the state is not colour alone) and its text,
/// muted and struck through when done. Exposed as a read-only check box with
/// its state.
fn check_item(checked: bool, t: &TextNode, cx: &RichTextCx, ids: &Cell<usize>) -> AnyElement {
    let c = cx.colors;
    let box_ = crate::controls::check_box_small_parts(
        checked,
        crate::controls::BoxColors {
            fill: c.accent,
            ground: c.raised,
            mark: c.on_accent,
            border: c.border_control,
        },
    )
    .debug_selector(move || {
        if checked {
            "canvas-check-checked".into()
        } else {
            "canvas-check-unchecked".into()
        }
    })
    .mt(themes::metrics::SPACE_1);
    div()
        .id(next_id(cx, ids))
        .flex()
        .items_start()
        .gap(themes::metrics::SPACE_4)
        .role(gpui::Role::CheckBox)
        .aria_label(SharedString::from(t.text.clone()))
        .aria_description(SharedString::from(
            t!(cx.localizer, "canvas-check-read-only").into_owned(),
        ))
        .aria_toggled(if checked {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .child(box_)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(checked, |d| d.text_color(c.muted).line_through())
                .child(text_element(t, cx, ids)),
        )
        .into_any_element()
}

fn render_node(n: &Node, cx: &RichTextCx, ids: &Cell<usize>) -> AnyElement {
    let c = cx.colors;
    match n {
        Node::Text(t) => text_element(t, cx, ids),
        Node::CardTitle(t) => div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(themes::metrics::FONT_SIZE_MD)
            .text_color(c.link)
            .child(text_element(t, cx, ids))
            .into_any_element(),
        Node::Heading(t) => div()
            .font_weight(FontWeight::BOLD)
            .text_lg()
            .child(text_element(t, cx, ids))
            .into_any_element(),
        Node::Code(t) => div()
            .w_full()
            .py(themes::metrics::SPACE_4)
            .px(themes::metrics::SPACE_5)
            .my_1()
            .rounded(themes::metrics::RADIUS_MD)
            .border_1()
            .border_color(c.code_border)
            .bg(c.code_bg)
            .text_color(c.text)
            .font_family(cx.code_font.clone())
            .text_sm()
            .line_height(relative(1.6))
            .children(
                t.lines
                    .iter()
                    .map(|(line, spans)| div().child(syntax_line(line, spans, &c))),
            )
            .into_any_element(),
        Node::Quote(children) => div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_2()
            .border_l_2()
            .border_color(c.border)
            .text_color(c.muted)
            .children(children.iter().map(|n| render_node(n, cx, ids)))
            .into_any_element(),
        Node::List { indent, items } => div()
            .flex()
            .flex_col()
            .pl(px(16.0 * (*indent as f32 + 1.0)))
            .children(items.iter().map(|(marker, t)| {
                div()
                    .flex()
                    .gap_1()
                    .child(div().min_w(px(14.0)).child(marker.clone()))
                    .child(div().flex_1().min_w_0().child(text_element(t, cx, ids)))
            }))
            .into_any_element(),
        Node::Check {
            indent,
            checked,
            items,
        } => div()
            .flex()
            .flex_col()
            .pl(themes::metrics::SPACE_6 * (*indent as f32 + 1.0))
            .children(items.iter().map(|t| check_item(*checked, t, cx, ids)))
            .into_any_element(),
        Node::Divider => div()
            .w_full()
            .h(px(1.0))
            .my_1()
            .bg(c.border)
            .into_any_element(),
        Node::Image { source, alt } => match cx.image {
            Some(hook) => hook(source, alt),
            None => div()
                .text_xs()
                .text_color(c.muted)
                .child(if alt.is_empty() {
                    t!(cx.localizer, "rich-image").into_owned()
                } else {
                    t!(cx.localizer, "rich-image-alt", alt = alt.as_ref() as &str).into_owned()
                })
                .into_any_element(),
        },
        Node::Context(items) => div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .text_xs()
            .text_color(c.muted)
            .children(items.iter().map(|n| render_node(n, cx, ids)))
            .into_any_element(),
        Node::Section {
            text,
            fields,
            accessory,
        } => {
            let mut left = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .children(text.iter().map(|n| render_node(n, cx, ids)));
            if !fields.is_empty() {
                left = left.child(div().flex().flex_wrap().gap_x_4().gap_y_1().children(
                    fields.iter().map(|f| {
                        div()
                            .w(themes::metrics::LAYOUT_FIELD_MD)
                            .child(text_element(f, cx, ids))
                    }),
                ));
            }
            let mut row = div().flex().gap_2().child(left);
            if let Some(a) = accessory {
                row = row.child(div().flex_none().child(render_node(a, cx, ids)));
            }
            row.into_any_element()
        }
        // The board's `.fields`: two equal columns, gap 8 by 24.
        Node::Fields(fields) => div()
            .grid()
            .grid_cols(2)
            .w_full()
            .gap_x(themes::metrics::SPACE_8)
            .gap_y(themes::metrics::SPACE_4)
            .children(fields.iter().map(|(k, v)| {
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(themes::metrics::SPACE_1)
                    .child(
                        div()
                            .text_size(themes::metrics::FONT_SIZE_XS)
                            .font_weight(themes::metrics::FONT_WEIGHT_BOLD)
                            .text_color(c.muted)
                            .child(text_element(k, cx, ids)),
                    )
                    .child(
                        div()
                            .text_size(themes::metrics::FONT_SIZE_SM)
                            .text_color(c.text)
                            .child(text_element(v, cx, ids)),
                    )
            }))
            .into_any_element(),
        Node::Actions {
            controls,
            interactive,
            open_label,
            open_url,
        } => {
            let hint: SharedString = t!(cx.localizer, "rich-actions-disabled")
                .into_owned()
                .into();
            let mut row = div().flex().flex_wrap().gap_2().items_center();
            let mut disabled = false;
            for (i, ctl) in controls.iter().enumerate() {
                let live = (*interactive && ctl.action.is_some())
                    .then(|| cx.message.clone().zip(cx.on_control.clone()))
                    .flatten();
                if let Some((message, on_control)) = live {
                    row = row.child(crate::app_controls::AppControl {
                        index: i,
                        uid: next_id(cx, ids).1,
                        control: ctl.clone(),
                        message,
                        on_control,
                        colors: c,
                    });
                    continue;
                }
                disabled = true;
                let kind = ctl.kind;
                let primary = i == 0 && kind == domain::ControlKind::Button;
                let (fill, border, text) = if primary {
                    (c.accent, c.accent, c.on_success)
                } else {
                    (c.raised, c.border, c.text)
                };
                let button = div()
                    .id(next_id(cx, ids))
                    .debug_selector(move || format!("app-control-{i}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(themes::metrics::SPACE_3)
                    .min_h(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
                    .h(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
                    .px(themes::metrics::SPACE_5)
                    .rounded(themes::metrics::RADIUS_SM)
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .text_color(text)
                    .text_size(themes::metrics::FONT_SIZE_XS)
                    .font_weight(themes::metrics::FONT_WEIGHT_MEDIUM)
                    // The board draws a control that cannot be pressed here at
                    // .55: it opens in the provider.
                    .opacity(0.55)
                    .tooltip(crate::reactions::tooltip_shared(hint.clone()))
                    .child(ctl.label.clone());
                row = row.child(match kind {
                    domain::ControlKind::Select | domain::ControlKind::DatePicker => button
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(c.muted),
                        )
                        .into_any_element(),
                    _ => button.into_any_element(),
                });
            }
            if !disabled && !controls.is_empty() {
                return row.into_any_element();
            }
            // The board's "Open in browser": 13 px, semibold, with the
            // external mark, and never underlined.
            let link = div()
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_1)
                .text_size(themes::metrics::FONT_SIZE_SM)
                .font_weight(themes::metrics::FONT_WEIGHT_SEMIBOLD)
                .text_color(c.link);
            row.child(match open_url {
                Some(u) => {
                    let u = u.clone();
                    let handler = cx.on_open_url.clone();
                    link.id(next_id(cx, ids))
                        .child(open_label.clone())
                        .child(
                            crate::icon::Icon::new(crate::icon::IconName::External)
                                .size(themes::metrics::ICON_SIZE_SM)
                                .color(c.link),
                        )
                        .on_click(move |_, window, app| {
                            open_link_external(&u, &handler, window, app);
                        })
                        .into_any_element()
                }
                None => link
                    .opacity(0.5)
                    .child(open_label.clone())
                    .into_any_element(),
            })
            .into_any_element()
        }
        Node::Table { header, rows } => div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(themes::metrics::RADIUS_MD)
            .overflow_hidden()
            .border_1()
            .border_color(c.border)
            .children(rows.iter().enumerate().map(|(ri, r)| {
                let head = *header && ri == 0;
                div()
                    .flex()
                    .when(ri > 0, |d| d.border_t_1().border_color(c.border))
                    .when(head, |d| {
                        d.bg(c.code_bg)
                            .text_size(themes::metrics::FONT_SIZE_XS)
                            .text_color(c.muted)
                    })
                    .children(r.iter().map(|cell| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(themes::metrics::LAYOUT_MSG_PAD_COZY)
                            .py(themes::metrics::SPACE_3)
                            .child(text_element(cell, cx, ids))
                    }))
            }))
            .into_any_element(),
        Node::Card { color, children } => {
            let bar = color
                // design: allow card colour is supplied by the message, not the theme
                .map(|v| color::rgb_to_hsla(gpui::rgb(v)));
            let mut card = div()
                .relative()
                .flex()
                .flex_col()
                .gap_1()
                .my_1()
                .py(themes::metrics::SPACE_5)
                .px(themes::metrics::SPACE_5)
                .min_w_0()
                .rounded(themes::metrics::RADIUS_MD)
                .border_1()
                .border_color(c.border)
                .bg(c.raised)
                .text_size(themes::metrics::FONT_SIZE_SM)
                .text_color(c.muted)
                .debug_selector(|| "rich-card".into())
                .children(children.iter().map(|n| render_node(n, cx, ids)));
            if let Some(bar) = bar {
                // A legacy attachment keeps the colour the message gives it,
                // as a strip inside the card's left edge.
                card = card.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(themes::metrics::LAYOUT_CARD_STRIPE)
                        .rounded_l(themes::metrics::RADIUS_XS)
                        .bg(bar),
                );
            }
            card.into_any_element()
        }
        Node::Call(n) => {
            let join = cx.on_join_live_call.clone();
            let open_url = cx.on_open_url.clone();
            render_call(n, c, next_id(cx, ids), move |a, w, app| match a {
                CallAction::OpenUrl(u) => open_external(u, &open_url, w, app),
                CallAction::JoinLiveCall(conv) => {
                    if let Some(j) = &join {
                        j(conv, w, app);
                    }
                }
            })
        }
        Node::Fallback(t) => div()
            .italic()
            .text_color(c.muted)
            .child(t.clone())
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_node_of(text: &str) -> TextNode {
        let mut t = TextNode::default();
        t.push(text, Style::default(), None);
        t
    }

    #[test]
    fn an_inline_suffix_follows_the_last_text_run() {
        let mut nodes = vec![Node::Text(text_node_of("Done"))];
        append_inline_suffix(&mut nodes, "(edited)");
        let Node::Text(t) = &nodes[0] else {
            panic!("still one text node");
        };
        assert_eq!(t.text, "Done (edited)");
        let last = t.spans.last().expect("the suffix is a span");
        assert_eq!(&t.text[last.range.clone()], "(edited)");
        assert_eq!(last.role, Some(Role::Subtle));
    }

    #[test]
    fn a_suffix_after_a_block_gets_its_own_line() {
        let mut nodes = vec![Node::Code(code_block(None, "let x = 1;"))];
        append_inline_suffix(&mut nodes, "(edited)");
        assert_eq!(nodes.len(), 2);
        let Node::Text(t) = &nodes[1] else {
            panic!("a text node holds the mark");
        };
        assert_eq!(t.text, "(edited)");
        assert_eq!(t.spans[0].role, Some(Role::Subtle));
    }
}
