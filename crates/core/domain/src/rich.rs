//! Neutral rich-text model that provider markup parsers render into.

use std::sync::Arc;

use crate::chart::Chart;
use crate::ids::{ConversationId, RemoteUrl, UserId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageRef {
    Provider(RemoteUrl),
    Web(Arc<str>),
    /// An absolute path to a file the user chose on this computer (the My
    /// GIFs folder). Never made from provider or message content.
    Local(Arc<str>),
}

/// `unicode` is set for standard emoji, `None` for custom (looked up by `shortcode`).
/// `skin_tone` is 1 (lightest) to 5 (darkest), whatever the provider numbers
/// its tones; providers convert at their boundary. Saved drafts store it too.
#[derive(Clone, Debug, PartialEq)]
pub struct EmojiRef {
    pub shortcode: Arc<str>,
    pub unicode: Option<Arc<str>>,
    pub skin_tone: Option<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broadcast {
    Here,
    Channel,
    Everyone,
}

/// Who a message addresses.
#[derive(Clone, Debug, PartialEq)]
pub enum Mention {
    User(UserId),
    Group(Arc<str>),
    Broadcast(Broadcast),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text {
        text: Arc<str>,
        style: Style,
    },
    Code(Arc<str>),
    Link {
        url: Arc<str>,
        label: Option<Arc<str>>,
        style: Style,
    },
    User {
        id: UserId,
        label: Option<Arc<str>>,
    },
    Conversation {
        id: ConversationId,
        label: Option<Arc<str>>,
    },
    Group {
        id: Arc<str>,
        label: Option<Arc<str>>,
    },
    Broadcast(Broadcast),
    Emoji(EmojiRef),
    Date {
        unix: i64,
        fallback: Arc<str>,
    },
    LineBreak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListStyle {
    Bullet,
    Ordered {
        start: u32,
    },
    /// A checklist item; each item is its own list (a checklist's items
    /// carry their own state).
    Check {
        checked: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlKind {
    Button,
    Select,
    DatePicker,
    Overflow,
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ControlStyle {
    #[default]
    Default,
    Primary,
    Danger,
}

/// One choice of a select or overflow control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlOption {
    pub label: Arc<str>,
    pub value: Arc<str>,
}

/// What the provider needs to hear a control pressed; the strings are opaque
/// to the app and sent back verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlRef {
    pub action_id: Arc<str>,
    pub block_id: Arc<str>,
    /// The control's own definition, as the provider wants it back.
    pub payload: Arc<str>,
    /// Where the control sits (message, attachment).
    pub container: Arc<str>,
}

/// A control in a message. `action: None` renders it disabled.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub label: Arc<str>,
    pub kind: ControlKind,
    pub style: ControlStyle,
    pub options: Vec<ControlOption>,
    /// The selected option value, or a `YYYY-MM-DD` date.
    pub initial: Option<Arc<str>>,
    pub action: Option<Arc<ControlRef>>,
    /// Names of the custom emoji that `label` and the option labels write as
    /// `:name:` and that are shown as images
    /// ([`custom_emoji_inlines`](crate::custom_emoji_inlines)).
    pub custom_emoji: Vec<Arc<str>>,
    /// Those labels written with emoji turned off: shown as written, even when
    /// they hold a name of `custom_emoji`.
    pub literal_texts: Vec<Arc<str>>,
    /// What to ask before the control is pressed.
    pub confirm: Option<Arc<ControlConfirm>>,
    /// A link button: the address a click opens, instead of a press.
    pub url: Option<Arc<str>>,
    /// Option groups of a select: each heading and the index of its first
    /// option.
    pub headings: Vec<(usize, Arc<str>)>,
}

/// The question a control asks before it is pressed. Empty texts and `None`
/// labels leave the client's own words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ControlConfirm {
    pub title: Arc<str>,
    pub text: Arc<str>,
    pub ok: Option<Arc<str>>,
    pub dismiss: Option<Arc<str>>,
    /// The app marked the question itself as destructive.
    pub danger: bool,
}

impl Control {
    /// A control with no action: shown disabled.
    pub fn inert(label: impl Into<Arc<str>>, kind: ControlKind) -> Self {
        Control {
            label: label.into(),
            kind,
            style: ControlStyle::Default,
            options: Vec::new(),
            initial: None,
            action: None,
            custom_emoji: Vec::new(),
            literal_texts: Vec::new(),
            confirm: None,
            url: None,
            headings: Vec::new(),
        }
    }
}

/// A control in the cell of a [`Block::Table`] at `row` and `cell`.
#[derive(Clone, Debug, PartialEq)]
pub struct CellControl {
    pub row: usize,
    pub cell: usize,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContextItem {
    Text(Vec<Inline>),
    Image { source: ImageRef, alt: Arc<str> },
}

/// Link unfurls and legacy attachments.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub color: Option<u32>,
    pub author: Option<Vec<Inline>>,
    pub title: Option<Inline>,
    pub body: Vec<Block>,
    pub fields: Vec<(Arc<str>, Vec<Inline>)>,
    pub image: Option<ImageRef>,
    pub thumb: Option<ImageRef>,
    pub footer: Option<Vec<Inline>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CallKind {
    Live,
    External { provider: Arc<str> },
}

/// A live call or third-party call shown in a message.
#[derive(Clone, Debug, PartialEq)]
pub struct CallCard {
    pub kind: CallKind,
    pub title: Option<Arc<str>>,
    pub join_url: Option<Arc<str>>,
    /// Unix seconds.
    pub started: Option<i64>,
    pub ended: Option<i64>,
    pub participants: Arc<[UserId]>,
    /// Who started the call (the room's creator), not the message's sender,
    /// which may be a bot posting on the creator's behalf.
    pub created_by: Option<UserId>,
}

/// Which lines a [`Columns`] block draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridLines {
    #[default]
    None,
    /// Between the rows.
    Rows,
    /// Around the whole block.
    Outer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnAlign {
    #[default]
    Start,
    Center,
    End,
}

/// Blocks side by side, in one or more rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    pub label: Option<Arc<str>>,
    pub lines: GridLines,
    pub rows: Vec<Vec<Column>>,
}

/// One cell of a [`Columns`] row; `share` is its part of the row's width,
/// relative to the other cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub share: u8,
    pub align: ColumnAlign,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub source: ImageRef,
    pub alt: Arc<str>,
}

/// One item of a [`Block::Tiles`]: a boxed title with its content. Unlike a
/// [`Card`] it is the message's own content, not a preview of a link, so it
/// is never collapsed or left out of notifications.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub picture: Option<Picture>,
    pub title: Vec<Inline>,
    pub subtitle: Vec<Inline>,
    pub body: Vec<Block>,
}

/// A link over part of the text of a [`Block::Code`]: `range` is in bytes of
/// that text, which holds what reads on screen (the label), not markup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeLink {
    pub range: std::ops::Range<usize>,
    pub url: Arc<str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Heading(Vec<Inline>),
    Quote(Vec<Block>),
    Code {
        lang: Option<Arc<str>>,
        text: Arc<str>,
        /// The links in `text`, in order and not overlapping.
        links: Arc<[CodeLink]>,
    },
    List {
        style: ListStyle,
        indent: u8,
        items: Vec<Vec<Inline>>,
    },
    Divider,
    Image {
        source: ImageRef,
        alt: Arc<str>,
        title: Option<Arc<str>>,
    },
    Context(Vec<ContextItem>),
    Section {
        text: Vec<Block>,
        fields: Vec<Vec<Inline>>,
        accessory: Option<Box<Block>>,
    },
    Actions(Vec<Control>),
    Table {
        header: bool,
        rows: Vec<Vec<Vec<Inline>>>,
        /// The cells that are a control. A surface that draws it puts it in
        /// place of the cell's text, which the others show.
        controls: Vec<CellControl>,
    },
    Card(Card),
    Columns(Columns),
    Tiles(Vec<Tile>),
    Chart(Arc<Chart>),
    Call(CallCard),
    Unsupported {
        fallback: Arc<str>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RichText {
    pub blocks: Arc<[Block]>,
}

impl RichText {
    pub fn plain(text: &str) -> RichText {
        let inline = Inline::Text {
            text: text.into(),
            style: Style::default(),
        };
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![inline])]),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Labels for mentions as `@label`, `#label`, emoji as unicode or
    /// `:shortcode:`, blocks separated by newlines, controls omitted.
    pub fn plain_text(&self) -> String {
        let mut parts = Vec::new();
        for b in self.blocks.iter() {
            block_plain(b, &mut parts);
        }
        parts.join("\n")
    }
}

fn inlines_plain(items: &[Inline]) -> String {
    let mut out = String::new();
    for i in items {
        match i {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Code(t) => out.push_str(t),
            Inline::Link { url, label, .. } => out.push_str(label.as_deref().unwrap_or(url)),
            Inline::User { id, label } => {
                out.push('@');
                out.push_str(label.as_deref().unwrap_or(&id.0));
            }
            Inline::Conversation { id, label } => {
                out.push('#');
                out.push_str(label.as_deref().unwrap_or(&id.0));
            }
            Inline::Group { id, label } => {
                let l = label.as_deref().unwrap_or(id);
                if !l.starts_with('@') {
                    out.push('@');
                }
                out.push_str(l);
            }
            Inline::Broadcast(b) => out.push_str(match b {
                Broadcast::Here => "@here",
                Broadcast::Channel => "@channel",
                Broadcast::Everyone => "@everyone",
            }),
            Inline::Emoji(e) => match &e.unicode {
                Some(u) => out.push_str(u),
                None => {
                    out.push(':');
                    out.push_str(&e.shortcode);
                    out.push(':');
                }
            },
            Inline::Date { fallback, .. } => out.push_str(fallback),
            Inline::LineBreak => out.push('\n'),
        }
    }
    out
}

fn block_plain(b: &Block, out: &mut Vec<String>) {
    match b {
        Block::Paragraph(i) | Block::Heading(i) => out.push(inlines_plain(i)),
        Block::Quote(bs) => bs.iter().for_each(|b| block_plain(b, out)),
        Block::Code { text, .. } => out.push(text.to_string()),
        Block::List { items, .. } => items.iter().for_each(|i| out.push(inlines_plain(i))),
        Block::Divider | Block::Actions(_) => {}
        Block::Image { alt, .. } => out.push(alt.to_string()),
        Block::Context(items) => {
            for i in items {
                match i {
                    ContextItem::Text(t) => out.push(inlines_plain(t)),
                    ContextItem::Image { alt, .. } => out.push(alt.to_string()),
                }
            }
        }
        Block::Section {
            text,
            fields,
            accessory,
        } => {
            text.iter().for_each(|b| block_plain(b, out));
            fields.iter().for_each(|f| out.push(inlines_plain(f)));
            if let Some(a) = accessory {
                block_plain(a, out);
            }
        }
        Block::Table { rows, .. } => {
            for r in rows {
                out.push(
                    r.iter()
                        .map(|c| inlines_plain(c))
                        .collect::<Vec<_>>()
                        .join("\t"),
                );
            }
        }
        Block::Card(c) => {
            if let Some(a) = &c.author {
                out.push(inlines_plain(a));
            }
            if let Some(t) = &c.title {
                out.push(inlines_plain(std::slice::from_ref(t)));
            }
            c.body.iter().for_each(|b| block_plain(b, out));
            for (k, v) in &c.fields {
                out.push(format!("{k}: {}", inlines_plain(v)));
            }
            if let Some(f) = &c.footer {
                out.push(inlines_plain(f));
            }
        }
        Block::Columns(c) => {
            out.extend(c.label.iter().map(|l| l.to_string()));
            for c in c.rows.iter().flatten() {
                c.blocks.iter().for_each(|b| block_plain(b, out));
            }
        }
        Block::Tiles(tiles) => {
            for t in tiles {
                out.extend(t.picture.iter().map(|p| p.alt.to_string()));
                for i in [&t.title, &t.subtitle] {
                    if !i.is_empty() {
                        out.push(inlines_plain(i));
                    }
                }
                t.body.iter().for_each(|b| block_plain(b, out));
            }
        }
        Block::Chart(c) => {
            out.push(c.title.to_string());
            out.extend(c.table(|v| v.to_string()).iter().map(|r| r.join("\t")));
        }
        Block::Call(c) => out.push(match &c.kind {
            CallKind::Live => "Call".to_string(),
            CallKind::External { provider } => format!("Call: {provider}"),
        }),
        Block::Unsupported { fallback } => out.push(fallback.to_string()),
    }
}
