//! Rich text rendering: [`build_nodes`] resolves a [`RichText`] against the
//! session (member names, dates, provider links) into a plain, testable
//! [`Node`] tree; [`render_rich_text`] turns that tree into GPUI elements.
//! Code is monospace with the snippet syntax colours; links go through [`open_link`].

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use domain::rich_view::{ColumnNode, SpanCx, SpanSource, block_node};
pub use domain::rich_view::{Node, Role, Span, TextNode};
use domain::{
    Block, CodeLink, ColumnAlign, ConversationId, GridLines, ImageRef, Inline, MessageId, RichText,
    UserId,
};
use gpui::{
    AnyElement, App, Div, FontStyle, HighlightStyle, Hsla, InteractiveText, IntoElement,
    SharedString, StrikethroughStyle, StyledText, TextLayout, UnderlineStyle, Window, div,
    prelude::*, px, relative,
};
use i18n::Localizer;
use jiff::tz::TimeZone;
use settings::Clock;
use themes::Theme;
use themes::{color, parla_tokens};

use crate::call_card::{CallAction, call_node, render_call};
use crate::links::{LinkAction, open_link};
use crate::text_selection::{self, Parts, Place, TextSelection};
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
    /// Readable text on a `success` fill (`ParlaTokens::on_success`).
    pub on_success: Hsla,
    /// Hover colours of the call card's Join, when the theme chose them.
    pub success_hover: Option<Hsla>,
    pub link_hover: Option<Hsla>,
    /// The theme's strengths for a pending row and a disabled control.
    pub pending: Option<f32>,
    pub disabled: Option<f32>,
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
    /// Ground of what the pointer is over (`bg.hover`).
    pub hover: Hsla,
    /// Series colours of a chart (`chart.1` ... `chart.8`).
    pub chart: [Hsla; 8],
    /// Styles of every syntax class (the theme's `syntax` block).
    pub syntax: themes::Syntax,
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
    /// The ground under selected text.
    pub selection: Hsla,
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
            on_success: t.on_success,
            success_hover: t.custom_success_hover(),
            link_hover: t.custom_link_hover(),
            pending: c.opacity.pending,
            disabled: c.opacity.disabled,
            subtle: t.text_subtle,
            code_keyword: t.code_keyword,
            code_string: t.code_string,
            code_function: t.code_function,
            code_comment: t.code_comment,
            code_number: t.code_number,
            code_type: t.code_type,
            hover: c.element_hover,
            chart: t.chart,
            syntax: t.syntax,
            accent: c.element_background,
            success_soft: t.success_soft,
            border_control: t.border_control,
            on_accent: c.text_on_accent,
            danger: theme.status().error,
            on_danger: t.danger_text,
            selection: t.selection_background,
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
            success_hover: self.success_hover.map(fade),
            link_hover: self.link_hover.map(fade),
            pending: self.pending,
            disabled: self.disabled,
            success_soft: fade(self.success_soft),
            subtle: fade(self.subtle),
            code_keyword: fade(self.code_keyword),
            code_string: fade(self.code_string),
            code_function: fade(self.code_function),
            code_comment: fade(self.code_comment),
            code_number: fade(self.code_number),
            code_type: fade(self.code_type),
            hover: fade(self.hover),
            chart: self.chart.map(fade),
            syntax: self.syntax.map_colors(fade),
            accent: fade(self.accent),
            border_control: fade(self.border_control),
            on_accent: fade(self.on_accent),
            danger: fade(self.danger),
            on_danger: fade(self.on_danger),
            selection: self.selection,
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
    pub action: ControlAction,
    /// What to ask before it is done.
    pub confirm: Option<Arc<domain::ControlConfirm>>,
    /// The control is drawn as destructive.
    pub danger: bool,
}

/// What a press does once nothing is left to ask.
#[derive(Clone)]
pub enum ControlAction {
    /// The press or choice goes to the provider.
    Send {
        control: Arc<domain::ControlRef>,
        input: domain::ControlInput,
    },
    /// A link button opens its address, through the host's handler if any,
    /// and presses its control when it has one.
    Open(Arc<str>, Option<OpenUrl>, Option<Arc<domain::ControlRef>>),
}

impl std::fmt::Debug for ControlAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ControlAction::Send { control, input } => f
                .debug_struct("Send")
                .field("control", control)
                .field("input", input)
                .finish(),
            ControlAction::Open(url, ..) => f.debug_tuple("Open").field(url).finish(),
        }
    }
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
    /// Opens the menu of a link; without it links have none.
    pub on_link_menu: Option<crate::link_menu::OnLinkMenu>,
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
    /// The view's text selection; without it the text cannot be selected.
    pub selection: Option<&'a TextSelection>,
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
            on_link_menu: None,
            image: None,
            emoji: None,
            on_join_live_call: None,
            on_control: None,
            controls_enabled: false,
            suffix: None,
            replaced_cards: &[],
            hide_cards: false,
            code: None,
            selection: None,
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

/// Runs `f` with the span context of `cx`: its source bridged to the
/// workspace names the domain resolves (no allocation).
fn with_span_cx<R>(cx: &RichTextCx, f: impl FnOnce(&SpanCx) -> R) -> R {
    let bridge = Bridge(cx.source);
    f(&SpanCx {
        source: &bridge,
        localizer: &cx.localizer,
        tz: &cx.tz,
        clock: cx.clock,
        custom_emoji_images: cx.emoji.is_some(),
    })
}

/// A [`TimelineSource`] as the domain's [`SpanSource`].
struct Bridge<'a>(&'a dyn TimelineSource);

impl SpanSource for Bridge<'_> {
    fn member(&self, id: &UserId) -> Option<&domain::Member> {
        self.0.member(id)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.0.self_user()
    }
    fn conversation(&self, id: &ConversationId) -> Option<&domain::Conversation> {
        self.0.conversation(id)
    }
    fn user_group(&self, id: &str) -> Option<&domain::UserGroup> {
        self.0.user_group(id)
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<ImageRef> {
        self.0.custom_emoji_image(shortcode)
    }
}

pub(crate) fn mention_name(cx: &RichTextCx, id: &domain::UserId, label: Option<&str>) -> String {
    with_span_cx(cx, |s| domain::rich_view::mention_name(s, id, label))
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
#[doc(hidden)]
pub fn code_block(lang: Option<&str>, text: &str) -> CodeBlock {
    CODE_BLOCK_BUILDS.with(|n| n.set(n.get() + 1));
    let language = match lang {
        Some(tag) => crate::snippet::fence_language(tag),
        None => Some(crate::snippet::detect_language(text)),
    };
    CodeBlock {
        lines: text
            .lines()
            .enumerate()
            .map(|(n, line)| {
                let spans = language
                    .filter(|_| n < crate::snippet::MAX_LINES)
                    .map_or_else(Vec::new, |l| crate::snippet_highlight::highlight(l, line));
                let shown = if line.is_empty() { " " } else { line };
                (SharedString::from(shown.to_string()), spans)
            })
            .collect(),
    }
}

/// What an app controls row needs from the session: whether its controls are
/// live, and the "Open in <provider>" link under it.
#[doc(hidden)]
pub struct ActionsContext {
    pub interactive: bool,
    pub open_label: String,
    pub open_url: Option<String>,
}

#[doc(hidden)]
pub fn actions_context(cx: &RichTextCx) -> ActionsContext {
    ActionsContext {
        interactive: cx.controls_enabled && cx.on_control.is_some() && cx.message.is_some(),
        open_label: t!(
            cx.localizer,
            "rich-open-in",
            provider = cx.source.provider_name()
        )
        .into_owned(),
        open_url: cx.message.as_ref().and_then(|id| cx.source.web_url(id)),
    }
}

/// Resolves `rt` against the session into a [`Node`] tree.
pub fn build_nodes(rt: &RichText, cx: &RichTextCx) -> Vec<Node> {
    with_span_cx(cx, |s| {
        rt.blocks
            .iter()
            .filter(|b| !(cx.hide_cards && is_preview_block(b)))
            .filter(|b| !card_is_replaced(b, cx.replaced_cards))
            .map(|b| block_node(b, s))
            .collect()
    })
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
        domain::rich_view::append_suffix(&mut nodes, suffix);
    }
    let ids = Walk::default();
    let body = div()
        .flex()
        .flex_col()
        .gap(themes::metrics::SPACE_2)
        .min_w_0()
        .children(nodes.iter().map(|n| render_node(n, cx, &ids)))
        .into_any_element();
    match cx.selection {
        Some(selection) => text_selection::selectable(body, cx.id, ids.parts, selection),
        None => body,
    }
}

/// What one render of a message counts and collects on its way down the tree.
#[derive(Default)]
struct Walk {
    /// Ids given out so far (see [`next_id`]).
    next: Cell<usize>,
    /// The texts drawn so far, for the selection.
    parts: Parts,
}

impl Walk {
    /// Gives the next text a list marker in a copy; builds it only when the
    /// message can be selected.
    fn lead(&self, cx: &RichTextCx, lead: impl FnOnce() -> String) {
        if cx.selection.is_some() {
            self.parts.lead(lead().into());
        }
    }
}

/// Records `text`, drawn by `child` in `layout`, for the selection: `len` is
/// the end of what can be selected and where inline code was padded.
fn selectable_text(
    child: AnyElement,
    text: &SharedString,
    (len, pads): (usize, Vec<usize>),
    layout: &TextLayout,
    cx: &RichTextCx,
    ids: &Walk,
) -> AnyElement {
    let Some(selection) = cx.selection else {
        return child;
    };
    let place = Place::Text(layout.clone());
    let ix = ids.parts.push(text.clone(), len, pads, place.clone());
    if !selection.is_in(cx.id) {
        return child;
    }
    text_selection::painted(
        child,
        ix,
        text.clone(),
        place,
        cx.colors.selection,
        selection,
    )
}

/// The end of the text of `t` without the "(edited)" mark and its space.
fn end_of_text(t: &TextNode) -> usize {
    match t.spans.last() {
        Some(s) if s.role == Some(Role::Subtle) => t.text[..s.range.start].trim_end().len(),
        _ => t.text.len(),
    }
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

fn next_id(cx: &RichTextCx, ids: &Walk) -> (&'static str, usize) {
    let n = ids.next.get();
    ids.next.set(n + 1);
    ("rich-text", cx.id.wrapping_mul(4096).wrapping_add(n))
}

/// The highlight of one span: its role plus its bold, italic, strike and underline.
pub fn highlight(span: &Span, cx: &RichTextCx) -> HighlightStyle {
    let mut h = role_highlight(span.role.as_ref(), &cx.colors);
    if span.style.bold {
        h.font_weight = Some(themes::metrics::font_weight_bold());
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
            h.font_weight = Some(themes::metrics::font_weight_semibold());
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
fn with_emoji(t: &TextNode, hook: ImageHook, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let mut row = div().flex().flex_wrap().items_center();
    let mut at = 0;
    let run = |from: usize, to: usize, cx: &RichTextCx, ids: &Walk| {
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
            ids.parts.gap("");
        }
        let name = &t.text[s.range.clone()];
        let emoji = hook(image, name.trim_matches(':'));
        row = row.child(match cx.selection {
            Some(selection) => {
                let bounds = Rc::default();
                let place = Place::Atom(Rc::clone(&bounds));
                let ix = ids
                    .parts
                    .push(name.to_string().into(), name.len(), Vec::new(), place);
                let ground = selection
                    .is_in(cx.id)
                    .then(|| (cx.colors.selection, selection.clone()));
                text_selection::atom(emoji, ix, bounds, ground)
            }
            None => emoji,
        });
        ids.parts.gap("");
        at = s.range.end;
    }
    if at < t.text.len() {
        row = row.child(run(at, t.text.len(), cx, ids));
    }
    ids.parts.gap("\n");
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

/// `t` in `frame`: a cell, item or value whose place counts. An empty one is
/// a part of the selection too, so a copy keeps the separators around it.
fn slot(frame: Div, t: &TextNode, cx: &RichTextCx, ids: &Walk) -> Div {
    if !t.text.is_empty() || cx.selection.is_none() {
        return frame.child(text_element(t, cx, ids));
    }
    let bounds = Rc::default();
    let place = Place::Atom(Rc::clone(&bounds));
    let ix = ids
        .parts
        .push(SharedString::default(), 0, Vec::new(), place);
    // As large as the frame, for the pointer to find it.
    let room = div().flex_1().into_any_element();
    let room = text_selection::atom(room, ix, bounds, None);
    frame.self_stretch().flex().child(room)
}

fn text_element(t: &TextNode, cx: &RichTextCx, ids: &Walk) -> AnyElement {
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
    let end = end_of_text(t);
    let code_pads = match cx.selection {
        Some(_) => domain::rich_view::code_pads(t),
        None => Vec::new(),
    };
    // The mention and code grounds are pills painted under the text, not the
    // text system's square fills.
    let mut chips = Vec::new();
    let highlights: Vec<_> = t
        .spans
        .iter()
        .map(|s| {
            let mut h = highlight(s, cx);
            if matches!(
                s.role,
                Some(Role::Code | Role::Mention { .. } | Role::Group { .. })
            ) && let Some(bg) = h.background_color.take()
            {
                chips.push((s.range.clone(), bg));
            }
            (s.range.clone(), h)
        })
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
            Some(Role::Mention { user: Some(u), .. }) if cx.source.opens_profiles() => {
                ranges.push(s.range.clone());
                targets.push(Target::User(u.clone()));
            }
            Some(Role::Group { id, .. }) if cx.source.opens_user_groups() => {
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
    let shown = SharedString::from(text);
    let whole = shown.clone();
    let styled = StyledText::new(shown.clone())
        .with_highlights(highlights)
        .with_font_family_overrides(code);
    let layout = styled.layout().clone();
    let selected_layout = layout.clone();
    let under = |child: AnyElement| {
        if end == 0 {
            return child;
        }
        selectable_text(child, &whole, (end, code_pads), &selected_layout, cx, ids)
    };
    let pills = |child: AnyElement| {
        if chips.is_empty() {
            return child;
        }
        crate::chip::ChipText {
            text: shown,
            layout,
            chips,
            child,
        }
        .into_any_element()
    };
    if ranges.is_empty() {
        return pills(under(styled.into_any_element()));
    }
    let wrap = |child: AnyElement| pills(under(child));
    clickable(styled, whole.clone(), ranges, targets, wrap, cx, ids)
}

/// `styled`, which shows `whole`, with each of `ranges` opening its target and
/// with its link menu; `wrap` paints around the text.
fn clickable(
    styled: StyledText,
    whole: SharedString,
    ranges: Vec<std::ops::Range<usize>>,
    targets: Vec<Target>,
    wrap: impl FnOnce(AnyElement) -> AnyElement,
    cx: &RichTextCx,
    ids: &Walk,
) -> AnyElement {
    let link_layout = styled.layout().clone();
    let links: Vec<_> = if cx.on_link_menu.is_some() {
        (ranges.iter().zip(&targets))
            .filter_map(|(range, target)| match target {
                Target::Url(url) if crate::link_menu::has_menu(url) => Some((range, url)),
                _ => None,
            })
            .map(|(range, url)| crate::link_menu::LinkSpot {
                range: range.clone(),
                url: url.clone().into(),
                label: whole[range.clone()].replace(ZWSP, "").into(),
                id: next_id(cx, ids).into(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let open = cx.on_open_conversation.clone();
    let open_user = cx.on_open_user.clone();
    let open_group = cx.on_open_group.clone();
    let open_url = cx.on_open_url.clone();
    let selection = cx.selection.cloned();
    let text =
        InteractiveText::new(next_id(cx, ids), styled).on_click(ranges, move |ix, window, app| {
            // The end of a drag over a link, not a click on it.
            if selection.as_ref().is_some_and(TextSelection::takes_click) {
                return;
            }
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
    let body = wrap(text.into_any_element());
    let body = match &cx.on_link_menu {
        Some(on_menu) if !links.is_empty() => crate::link_menu::LinkArea {
            child: body,
            text: Some((whole, link_layout)),
            links,
            on_menu: on_menu.clone(),
            open: cx.on_open_url.clone(),
        }
        .into_any_element(),
        _ => body,
    };
    // `InteractiveText` sets the pointing-hand cursor over clickable ranges.
    div().relative().child(body).into_any_element()
}

/// The resolved colours of the six classes every theme colours (`code.*`).
// design: allow return type, not a colour literal
pub(crate) fn class_colors(c: &RichColors) -> [gpui::Hsla; 6] {
    [
        c.code_keyword,
        c.code_string,
        c.code_function,
        c.code_comment,
        c.code_number,
        c.code_type,
    ]
}

/// One line of a code block: its text with the syntax spans coloured.
fn syntax_line(
    text: &SharedString,
    spans: &[(std::ops::Range<usize>, crate::snippet_highlight::Class)],
    c: &RichColors,
) -> StyledText {
    StyledText::new(text.clone()).with_highlights(crate::snippet::highlights(
        spans,
        &c.syntax,
        class_colors(c),
    ))
}

/// The styles of a code line with links: the syntax colours stay, a link adds
/// its underline, and text no syntax class colours takes the link colour.
pub fn code_line_highlights(
    spans: &[(std::ops::Range<usize>, crate::snippet_highlight::Class)],
    links: &[(std::ops::Range<usize>, Arc<str>)],
    c: &RichColors,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let syntax: Vec<_> = crate::snippet::highlights(spans, &c.syntax, class_colors(c)).collect();
    let over = links.iter().map(|(r, url)| {
        let role = Role::Link(url.clone());
        (r.clone(), role_highlight(Some(&role), c))
    });
    // `combine_highlights` blends two colours in no fixed order, so the syntax
    // colour is put back.
    gpui::combine_highlights(syntax.clone(), over)
        .map(|(at, mut style)| {
            let n = syntax.partition_point(|(r, _)| r.end < at.end);
            if let Some((r, under)) = syntax.get(n)
                && r.start <= at.start
            {
                style.color = under.color.or(style.color);
            }
            (at, style)
        })
        .collect()
}

/// A code line with links over it, styled by [`code_line_highlights`], each link opening as one in prose does.
fn linked_line(
    line: &SharedString,
    spans: &[(std::ops::Range<usize>, crate::snippet_highlight::Class)],
    links: Vec<(std::ops::Range<usize>, Arc<str>)>,
    cx: &RichTextCx,
    ids: &Walk,
) -> AnyElement {
    let styled = StyledText::new(line.clone())
        .with_highlights(code_line_highlights(spans, &links, &cx.colors));
    let layout = styled.layout().clone();
    let (ranges, targets) = links
        .into_iter()
        .map(|(r, url)| (r, Target::Url(url)))
        .unzip();
    let wrap = |child: AnyElement| {
        selectable_text(child, line, (line.len(), Vec::new()), &layout, cx, ids)
    };
    clickable(styled, line.clone(), ranges, targets, wrap, cx, ids)
}

/// The parts of `links` on the line `at` of the block, from the line's start.
fn links_on(
    links: &[CodeLink],
    at: std::ops::Range<usize>,
) -> Vec<(std::ops::Range<usize>, Arc<str>)> {
    let first = links.partition_point(|l| l.range.end <= at.start);
    links[first..]
        .iter()
        .take_while(|l| l.range.start < at.end)
        .map(|l| {
            let from = l.range.start.max(at.start) - at.start;
            let to = l.range.end.min(at.end) - at.start;
            (from..to, l.url.clone())
        })
        .collect()
}

/// One read-only checklist item: a check box (filled with the accent and a
/// check mark when done, so the state is not colour alone) and its text,
/// muted and struck through when done. Exposed as a read-only check box with
/// its state.
fn check_item(checked: bool, t: &TextNode, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let c = cx.colors;
    ids.lead(cx, || if checked { "[x] " } else { "[ ] " }.to_string());
    let box_ = crate::controls::check_box_small_parts(
        "check",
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
        .child(slot(
            div()
                .flex_1()
                .min_w_0()
                .when(checked, |d| d.text_color(c.muted).line_through()),
            t,
            cx,
            ids,
        ))
        .into_any_element()
}

/// The app's control `ctl`, the `index`th of its row or table, and whether it
/// can be pressed; one that cannot is drawn disabled in `style`.
fn control_element(
    index: usize,
    ctl: &domain::Control,
    style: domain::ControlStyle,
    interactive: bool,
    cx: &RichTextCx,
    ids: &Walk,
) -> (AnyElement, bool) {
    let c = cx.colors;
    // A link button opens its address even where nothing can be pressed.
    let live = (ctl.url.is_some() || (interactive && ctl.action.is_some()))
        .then(|| cx.message.clone().zip(cx.on_control.clone()))
        .flatten();
    // Only where this surface draws custom emoji at all.
    let pictures: crate::app_controls::Pictures = match cx.emoji {
        Some(_) => ctl
            .custom_emoji
            .iter()
            .filter_map(|n| Some((n.clone(), cx.source.custom_emoji_image(n)?)))
            .collect(),
        None => Vec::new(),
    };
    if let Some((message, on_control)) = live {
        let control = crate::app_controls::AppControl {
            index,
            uid: next_id(cx, ids).1,
            control: domain::Control {
                action: ctl.action.clone().filter(|_| interactive),
                ..ctl.clone()
            },
            pictures,
            message,
            on_control,
            on_open_url: cx.on_open_url.clone(),
            on_link_menu: cx.on_link_menu.clone(),
            colors: c,
            selection: cx.selection.cloned(),
        };
        return (control.into_any_element(), true);
    }
    let kind = ctl.kind;
    let hint: SharedString = t!(cx.localizer, "rich-actions-disabled")
        .into_owned()
        .into();
    let (fill, border, text) = crate::app_controls::frame_colors(style, &c);
    let button = div()
        .id(next_id(cx, ids))
        .debug_selector(move || format!("app-control-{index}"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(themes::metrics::SPACE_3)
        .min_h(themes::metrics::LAYOUT_TITLEBAR_BUTTON)
        .h(themes::metrics::ruled_rows(
            themes::metrics::LAYOUT_TITLEBAR_BUTTON,
            &[themes::metrics::font_size_xs()],
            themes::metrics::border_width_hairline() * 2.0,
        ))
        .px(themes::metrics::SPACE_5)
        .rounded(themes::metrics::radius_sm())
        .border(themes::metrics::border_width_hairline())
        .border_color(border)
        .bg(fill)
        .text_color(text)
        .text_size(themes::metrics::font_size_xs())
        .font_weight(themes::metrics::font_weight_medium())
        // The board draws a control that cannot be pressed here at
        // .55: it opens in the provider.
        .opacity(c.disabled.unwrap_or(0.55))
        .tooltip(crate::reactions::tooltip_shared(hint.clone()))
        .child(crate::app_controls::label_element(
            &ctl.label,
            &pictures,
            &ctl.literal_texts,
        ));
    let button = match kind {
        domain::ControlKind::Select | domain::ControlKind::DatePicker => button
            .child(
                crate::icon::Icon::new(crate::icon::IconName::ChevDown)
                    .size(themes::metrics::ICON_SIZE_SM)
                    .color(c.muted),
            )
            .into_any_element(),
        _ => button.into_any_element(),
    };
    (button, false)
}

/// `el`, which stands for the text `t`, as a part of the selection: a copy
/// has the text.
fn in_selection(el: AnyElement, t: &TextNode, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let Some(selection) = cx.selection else {
        return el;
    };
    let bounds = Rc::default();
    let place = Place::Atom(Rc::clone(&bounds));
    let ix = ids
        .parts
        .push(t.text.clone().into(), t.text.len(), Vec::new(), place);
    let ground = selection
        .is_in(cx.id)
        .then(|| (cx.colors.selection, selection.clone()));
    text_selection::atom(el, ix, bounds, ground)
}

fn render_node(n: &Node, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let c = cx.colors;
    match n {
        Node::Text(t) => text_element(t, cx, ids),
        Node::CardTitle(t) => card_title(t, c.link, cx, ids),
        Node::Heading(t) => div()
            .font_weight(themes::metrics::font_weight_bold())
            .text_size(themes::metrics::text_lg())
            .child(text_element(t, cx, ids))
            .into_any_element(),
        Node::Code { lang, text, links } => {
            let t = match cx.code {
                Some(cache) => cache.get_or_build(lang, text),
                None => code_block(lang.as_deref(), text),
            };
            // Detected only for the label and colours of an untagged block.
            let language = match lang.as_deref() {
                Some(tag) => crate::snippet::fence_language(tag),
                None => Some(crate::snippet::detect_language(text)),
            };
            let (name, n) = next_id(cx, ids);
            let header = crate::code_block_header::CodeBlockHeader::new(
                format!("{name}-code-{n}"),
                language,
                text.clone(),
                &cx.localizer,
            )
            .selection(cx.selection.cloned());
            // Where each line starts and ends in the text, for its links.
            let mut ends = text.split_inclusive('\n').scan(0, |at, l| {
                let start = *at;
                *at += l.len();
                Some(start..start + l.trim_end_matches(['\r', '\n']).len())
            });
            let body = div()
                .debug_selector(|| "code-body".into())
                .py(themes::metrics::SPACE_4)
                .px(themes::metrics::SPACE_5)
                .font_family(cx.code_font.clone())
                .text_size(themes::metrics::text_sm())
                .line_height(relative(themes::metrics::line_height_code()))
                .children(t.lines.iter().enumerate().map(|(n, (line, spans))| {
                    let at = ends.next().unwrap_or_default();
                    let on_line = links_on(links, at);
                    if !on_line.is_empty() {
                        return div()
                            .debug_selector(move || format!("code-link-line-{n}"))
                            .child(linked_line(line, spans, on_line, cx, ids));
                    }
                    let styled = syntax_line(line, spans, &c);
                    let layout = styled.layout().clone();
                    // A blank line is drawn as a space.
                    let end = if line.as_ref() == " " { 0 } else { line.len() };
                    div().child(selectable_text(
                        styled.into_any_element(),
                        line,
                        (end, Vec::new()),
                        &layout,
                        cx,
                        ids,
                    ))
                }));
            div()
                .w_full()
                .my(themes::metrics::SPACE_2)
                .overflow_hidden()
                .rounded(themes::metrics::radius_md())
                .border(themes::metrics::border_width_hairline())
                .border_color(c.code_border)
                .bg(c.code_bg)
                .text_color(c.text)
                .child(header)
                .child(body)
                .into_any_element()
        }
        Node::Quote(children) => div()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_2)
            .pl(themes::metrics::SPACE_4)
            .border_l(themes::metrics::border_width_strong())
            .border_color(c.border)
            .text_color(c.muted)
            .children(children.iter().map(|n| render_node(n, cx, ids)))
            .into_any_element(),
        Node::List { indent, items } => div()
            .flex()
            .flex_col()
            .pl(themes::metrics::SPACE_6 * (*indent as f32 + 1.0))
            .children(items.iter().map(|(marker, t)| {
                ids.lead(cx, || format!("{marker} "));
                div()
                    .flex()
                    .gap(themes::metrics::SPACE_2)
                    .child(
                        div()
                            .min_w(themes::metrics::LAYOUT_LIST_MARKER_WIDTH)
                            .child(marker.clone()),
                    )
                    .child(slot(div().flex_1().min_w_0(), t, cx, ids))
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
            .h(themes::metrics::border_width_hairline())
            .my(themes::metrics::SPACE_2)
            .bg(c.border)
            .into_any_element(),
        Node::Image { source, alt } => match cx.image {
            Some(hook) => hook(source, alt),
            None => div()
                .text_size(themes::metrics::text_xs())
                .text_color(c.muted)
                .child(if alt.is_empty() {
                    t!(cx.localizer, "rich-image").into_owned()
                } else {
                    t!(cx.localizer, "rich-image-alt", alt = alt.as_ref() as &str).into_owned()
                })
                .into_any_element(),
        },
        Node::Context(items) => {
            let before = ids.parts.len();
            let row = div()
                .flex()
                .flex_wrap()
                .gap(themes::metrics::SPACE_4)
                .items_center()
                .text_size(themes::metrics::text_xs())
                .text_color(c.muted)
                .children(items.iter().map(|n| {
                    // Images are not text: only texts have a space between.
                    let first = ids.parts.len() == before;
                    ids.parts.gap(if first { "\n" } else { " " });
                    render_node(n, cx, ids)
                }));
            ids.parts.gap("\n");
            row.into_any_element()
        }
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
                .gap(themes::metrics::SPACE_2)
                .children(text.iter().map(|n| render_node(n, cx, ids)));
            if !fields.is_empty() {
                left = left.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(themes::metrics::SPACE_6)
                        .gap_y(themes::metrics::SPACE_2)
                        .children(fields.iter().map(|f| {
                            div()
                                .w(themes::metrics::LAYOUT_FIELD_MD)
                                .child(text_element(f, cx, ids))
                        })),
                );
            }
            let mut row = div().flex().gap(themes::metrics::SPACE_4).child(left);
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
                    .child(slot(
                        div()
                            .text_size(themes::metrics::font_size_xs())
                            .font_weight(themes::metrics::font_weight_bold())
                            .text_color(c.muted),
                        k,
                        cx,
                        ids,
                    ))
                    .child({
                        ids.parts.gap(": ");
                        slot(
                            div()
                                .text_size(themes::metrics::font_size_sm())
                                .text_color(c.text),
                            v,
                            cx,
                            ids,
                        )
                    })
            }))
            .into_any_element(),
        Node::Actions(controls) => {
            let ActionsContext {
                interactive,
                open_label,
                open_url,
            } = actions_context(cx);
            let mut row = div()
                .flex()
                .flex_wrap()
                .gap(themes::metrics::SPACE_4)
                .items_center();
            let mut disabled = false;
            for (i, ctl) in controls.iter().enumerate() {
                // The first button of a disabled row reads as the main one.
                let style = if i == 0 && ctl.kind == domain::ControlKind::Button {
                    domain::ControlStyle::Primary
                } else {
                    domain::ControlStyle::Default
                };
                let (el, live) = control_element(i, ctl, style, interactive, cx, ids);
                disabled |= !live;
                row = row.child(el);
            }
            if !disabled && !controls.is_empty() {
                return row.into_any_element();
            }
            row.child(open_in_provider(open_label, open_url, cx, ids))
                .into_any_element()
        }
        Node::Table {
            header,
            rows,
            controls,
        } => {
            let actions = (!controls.is_empty()).then(|| actions_context(cx));
            let interactive = actions.as_ref().is_some_and(|a| a.interactive);
            let mut disabled = false;
            let table = div()
                .flex()
                .flex_col()
                .w_full()
                .rounded(themes::metrics::radius_md())
                .overflow_hidden()
                .border(themes::metrics::border_width_hairline())
                .border_color(c.border)
                .children(rows.iter().enumerate().map(|(ri, r)| {
                    let head = *header && ri == 0;
                    div()
                        .flex()
                        .when(ri > 0, |d| {
                            d.border_t(themes::metrics::border_width_hairline())
                                .border_color(c.border)
                        })
                        .when(head, |d| {
                            d.bg(c.code_bg)
                                .text_size(themes::metrics::font_size_xs())
                                .text_color(c.muted)
                        })
                        .children(r.iter().enumerate().map(|(ci, cell)| {
                            if ci > 0 {
                                ids.parts.gap("\t");
                            }
                            let frame = div()
                                .flex_1()
                                .min_w_0()
                                .px(themes::metrics::LAYOUT_MSG_PAD_COZY)
                                .py(themes::metrics::SPACE_3);
                            let button = controls.iter().position(|b| b.row == ri && b.cell == ci);
                            let Some(i) = button else {
                                return slot(frame, cell, cx, ids);
                            };
                            let ctl = &controls[i].control;
                            let (el, live) =
                                control_element(i, ctl, ctl.style, interactive, cx, ids);
                            disabled |= !live;
                            frame
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .child(in_selection(el, cell, cx, ids))
                        }))
                }));
            match actions {
                Some(a) if disabled => div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(themes::metrics::SPACE_4)
                    .w_full()
                    .child(table)
                    .child(open_in_provider(a.open_label, a.open_url, cx, ids))
                    .into_any_element(),
                _ => table.into_any_element(),
            }
        }
        Node::Card { color, children } => {
            let bar = color
                // design: allow card colour is supplied by the message, not the theme
                .map(|v| color::rgb_to_hsla(gpui::rgb(v)));
            let mut card = div()
                .relative()
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_2)
                .my(themes::metrics::SPACE_2)
                .py(themes::metrics::SPACE_5)
                .px(themes::metrics::SPACE_5)
                .min_w_0()
                .rounded(themes::metrics::radius_md())
                .border(themes::metrics::border_width_hairline())
                .border_color(c.border)
                .bg(c.raised)
                .text_size(themes::metrics::font_size_sm())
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
                        .rounded_l(themes::metrics::radius_xs())
                        .bg(bar),
                );
            }
            card.into_any_element()
        }
        Node::Call(card) => {
            let n = &call_node(card, cx);
            let join = cx.on_join_live_call.clone();
            let open_url = cx.on_open_url.clone();
            let selection = cx.selection.cloned();
            render_call(n, c, next_id(cx, ids), move |a, w, app| {
                if text_selection::ends_drag(selection.as_ref()) {
                    return;
                }
                match a {
                    CallAction::OpenUrl(u) => open_external(u, &open_url, w, app),
                    // Joining a call this device is in raises its window.
                    CallAction::JoinLiveCall(conv) | CallAction::OpenLiveCall(conv) => {
                        if let Some(j) = &join {
                            j(conv, w, app);
                        }
                    }
                }
            })
        }
        Node::Columns { label, lines, rows } => columns(label.as_ref(), *lines, rows, cx, ids),
        Node::Tiles(tiles) => div()
            .flex()
            .flex_wrap()
            .gap(themes::metrics::SPACE_4)
            .children(tiles.iter().enumerate().map(|(i, nodes)| {
                div()
                    .debug_selector(move || format!("rich-tile-{i}"))
                    .flex()
                    .flex_col()
                    .gap(themes::metrics::SPACE_2)
                    .flex_grow(1.0)
                    .flex_basis(themes::metrics::LAYOUT_FIELD_MD)
                    .min_w_0()
                    .p(themes::metrics::SPACE_5)
                    .rounded(themes::metrics::radius_md())
                    .border(themes::metrics::border_width_hairline())
                    .border_color(c.border)
                    .bg(c.raised)
                    .text_size(themes::metrics::font_size_sm())
                    .children(nodes.iter().map(|n| match n {
                        // Only a title that is a link looks like one.
                        Node::CardTitle(t) => card_title(t, c.text, cx, ids),
                        n => render_node(n, cx, ids),
                    }))
            }))
            .into_any_element(),
        Node::Chart(chart) => {
            crate::chart::render_chart(chart, &c, &cx.localizer, || next_id(cx, ids))
        }
        Node::Fallback(t) => unsupported(t, cx, ids),
    }
}

fn card_title(t: &TextNode, colour: Hsla, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    div()
        .font_weight(themes::metrics::font_weight_semibold())
        .text_size(themes::metrics::font_size_md())
        .text_color(colour)
        .child(text_element(t, cx, ids))
        .into_any_element()
}

/// A grid of columns, each as wide as its share. A row whose columns would
/// get too narrow (the thread panel) wraps them below each other.
fn columns(
    label: Option<&TextNode>,
    lines: GridLines,
    rows: &[Vec<ColumnNode>],
    cx: &RichTextCx,
    ids: &Walk,
) -> AnyElement {
    let c = cx.colors;
    let ruled = lines != GridLines::None;
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(themes::metrics::SPACE_4)
        .children(label.map(|l| text_element(l, cx, ids)))
        .children(rows.iter().enumerate().map(|(ri, row)| {
            div()
                .flex()
                .flex_wrap()
                .gap(themes::metrics::SPACE_6)
                .when(ruled && ri > 0, |d| {
                    d.pt(themes::metrics::SPACE_4)
                        .border_t(themes::metrics::border_width_hairline())
                        .border_color(c.border)
                })
                .children(row.iter().enumerate().map(|(ci, col)| {
                    let share = f32::from(col.share.max(1));
                    div()
                        .debug_selector(move || format!("rich-column-{ri}-{ci}"))
                        .flex()
                        .flex_col()
                        .gap(themes::metrics::SPACE_2)
                        .flex_grow(share)
                        .flex_basis(themes::metrics::LAYOUT_FIELD_SM * share)
                        .min_w_0()
                        .map(|d| match col.align {
                            ColumnAlign::Start => d,
                            ColumnAlign::Center => d.text_align(gpui::TextAlign::Center),
                            ColumnAlign::End => d.text_align(gpui::TextAlign::Right),
                        })
                        .children(col.children.iter().map(|n| render_node(n, cx, ids)))
                }))
        }))
        .when(lines == GridLines::Outer, |d| {
            d.p(themes::metrics::SPACE_5)
                .rounded(themes::metrics::radius_md())
                .border(themes::metrics::border_width_hairline())
                .border_color(c.border)
        })
        .into_any_element()
}

/// Content Parla cannot show: says so, with the text it carries and the way
/// to the original.
fn unsupported(text: &str, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let c = cx.colors;
    let note: SharedString = if text.is_empty() {
        t!(cx.localizer, "rich-unsupported").into_owned().into()
    } else {
        t!(cx.localizer, "rich-unsupported-text", text = text)
            .into_owned()
            .into()
    };
    let ActionsContext {
        open_label,
        open_url,
        ..
    } = actions_context(cx);
    let styled = StyledText::new(note.clone());
    let layout = styled.layout().clone();
    let note = selectable_text(
        styled.into_any_element(),
        &note,
        (note.len(), Vec::new()),
        &layout,
        cx,
        ids,
    );
    div()
        .debug_selector(|| "rich-unsupported".into())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(themes::metrics::SPACE_5)
        .gap_y(themes::metrics::SPACE_1)
        .px(themes::metrics::SPACE_5)
        .py(themes::metrics::SPACE_3)
        .rounded(themes::metrics::radius_md())
        .border(themes::metrics::border_width_hairline())
        .border_color(c.border)
        .text_size(themes::metrics::font_size_sm())
        .text_color(c.muted)
        .child(div().min_w_0().child(note))
        .children(open_url.map(|u| open_in_provider(open_label, Some(u), cx, ids)))
        .into_any_element()
}

/// The board's "Open in browser": 13 px, semibold, with the external mark, and
/// never underlined. Dimmed when the message has no address.
fn open_in_provider(label: String, url: Option<String>, cx: &RichTextCx, ids: &Walk) -> AnyElement {
    let c = cx.colors;
    let link = div()
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_1)
        .text_size(themes::metrics::font_size_sm())
        .font_weight(themes::metrics::font_weight_semibold())
        .text_color(c.link);
    let Some(url) = url else {
        return link
            .opacity(c.disabled.unwrap_or(0.5))
            .child(label)
            .into_any_element();
    };
    let handler = cx.on_open_url.clone();
    let selection = cx.selection.cloned();
    let menu = (cx.on_link_menu.clone())
        .filter(|_| crate::link_menu::has_menu(&url))
        .map(|on_menu| {
            let spot = crate::link_menu::LinkSpot {
                range: 0..0,
                url: url.clone().into(),
                label: label.clone().into(),
                id: next_id(cx, ids).into(),
            };
            (on_menu, spot, handler.clone())
        });
    let link = link
        .id(next_id(cx, ids))
        .child(label)
        .child(
            crate::icon::Icon::new(crate::icon::IconName::External)
                .size(themes::metrics::ICON_SIZE_SM)
                .color(c.link),
        )
        .on_click(move |_, window, app| {
            if !text_selection::ends_drag(selection.as_ref()) {
                open_link_external(&url, &handler, window, app);
            }
        })
        .into_any_element();
    match menu {
        Some((on_menu, spot, open)) => crate::link_menu::LinkArea {
            child: link,
            text: None,
            links: vec![spot],
            on_menu,
            open,
        }
        .into_any_element(),
        None => link,
    }
}
