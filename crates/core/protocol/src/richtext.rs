//! Rich text (§8.7).

use serde::{Deserialize, Serialize};

string_enum!(ListStyle { Bullet = "bullet", Ordered = "ordered" });
string_enum!(BroadcastScope { Here = "here", Channel = "channel", Everyone = "everyone" });

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Content {
    #[serde(default)]
    pub blocks: Vec<Block>,
}

impl Content {
    /// A single paragraph of plain text.
    pub fn text(text: &str) -> Self {
        Self {
            blocks: vec![Block::Paragraph {
                inlines: vec![Inline::Text {
                    text: text.to_owned(),
                    style: TextStyle::default(),
                }],
            }],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextStyle {
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub strike: bool,
    #[serde(default, skip_serializing_if = "crate::is_false")]
    pub code: bool,
}

impl TextStyle {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListItem {
    #[serde(default)]
    pub inlines: Vec<Inline>,
    #[serde(default, skip_serializing_if = "crate::is_zero")]
    pub indent: u32,
}

open_enum!(
    /// A block of rich text. Unknown types are kept as raw JSON (R5).
    Block / KnownBlock {
    Paragraph { inlines: Vec<Inline> } = "paragraph",
    Heading { inlines: Vec<Inline>, level: u8 } = "heading",
    Quote { blocks: Vec<Block> } = "quote",
    Code {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] language: Option<String>
    } = "code",
    List {
        style: ListStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")] start: Option<u32>,
        items: Vec<ListItem>
    } = "list",
    Divider {} = "divider",
    Image {
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] alt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")] height: Option<u32>
    } = "image",
    Table {
        rows: Vec<Vec<Vec<Inline>>>,
        #[serde(default, skip_serializing_if = "crate::is_false")] header: bool
    } = "table",
    Card {
        #[serde(default, skip_serializing_if = "Option::is_none")] title: Option<String>,
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] image_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] site: Option<String>
    } = "card",
    Call {
        call_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] kind: Option<String>
    } = "call",
});

open_enum!(
    /// An inline of rich text. Unknown types are kept as raw JSON (R5).
    Inline / KnownInline {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "TextStyle::is_plain")] style: TextStyle
    } = "text",
    Link { url: String, #[serde(default)] inlines: Vec<Inline> } = "link",
    User { id: String } = "user",
    Conversation { id: String } = "conversation",
    UserGroup { id: String } = "user_group",
    Broadcast { scope: BroadcastScope } = "broadcast",
    Emoji {
        #[serde(default, skip_serializing_if = "Option::is_none")] name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] unicode: Option<String>
    } = "emoji",
    Date {
        ts: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")] format: Option<String>
    } = "date",
    LineBreak {} = "line_break",
});
