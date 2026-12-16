//! The view tree a plugin hands the app to draw, as plain data.
//!
//! This mirrors the WIT `view` interface of `parla:client-plugin`
//! (`crates/plugins/parla_client_plugin_api/wit/view.wit`) one to one, without any
//! WebAssembly type: `client_plugin_host` converts a guest's tree into these types
//! and validates it, `components` draws it, and neither depends on the
//! other. A tree is a flat node list in document order; every node but node
//! 0 names its parent by index. Colours are semantic tones only.

mod validate;

pub use validate::{ViewError, apply_patch, kind_name, measure, valid_image_key, validate};

/// Assigned by the host to every view: panels, windows, rendered links.
pub type ViewId = String;
/// A node's id inside its tree, chosen by the plugin.
pub type NodeId = String;

/// At most this many nodes per tree.
pub const MAX_NODES: usize = 2_000;
/// At most this many measured bytes per tree (see `view.wit`, rule 8).
pub const MAX_BYTES: usize = 262_144;
/// The longest `view:<key>` image key (see `ui.wit`, `set-image`).
pub const MAX_IMAGE_KEY_BYTES: usize = 32;
/// At most this many header actions (see `view.wit`, rule 8).
pub const MAX_HEADER_ACTIONS: usize = 6;
/// At most this many header menu items (see `view.wit`, rule 8).
pub const MAX_HEADER_MENU: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
    Accent,
    Success,
    Warning,
    Danger,
    Info,
    Muted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonLook {
    Primary,
    Default,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeBlock {
    pub text: String,
    pub language: Option<String>,
    pub line_numbers: bool,
    /// First and last highlighted line, 1-based, inclusive.
    pub highlight: Option<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

/// A review note shown under a hunk line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffNote {
    /// Index into the hunk's `lines`; the note is drawn after that line.
    pub line: u32,
    pub author: String,
    pub body: String,
    pub when: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
    pub notes: Vec<DiffNote>,
    /// When above 0 the host draws an "N hidden lines" row before the hunk
    /// (not expandable in API 0.2).
    pub hidden_before: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffBlock {
    pub split: bool,
    pub hunks: Vec<DiffHunk>,
    /// A per-file head with the path; `None` draws the hunks alone.
    pub title: Option<String>,
    /// `Some` adds a Viewed box to the head; its toggle sends
    /// `Change { node, Toggle }` and the node needs an id.
    pub viewed: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableBlock {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub selectable: bool,
    pub load_more: bool,
}

/// A virtual list; its children are the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListBlock {
    pub selectable: bool,
    pub load_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEntry {
    pub label: String,
    pub depth: u16,
    pub expandable: bool,
    pub expanded: bool,
    pub selected: bool,
    /// `Some` draws a check box; a toggle sends `ViewEvent::Check`.
    pub checked: Option<bool>,
    /// A short trailing note such as "+12 -3".
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeBlock {
    pub entries: Vec<TreeEntry>,
    /// The filter field's placeholder; `Some` shows a host-side filter.
    pub filter: Option<String>,
}

/// Which side the side pane sits on and whether the user can resize it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SplitBlock {
    pub side_start: bool,
    pub resizable: bool,
}

/// Header chrome a plugin adds to its panel or window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderSpec {
    pub badge: Option<BadgeBlock>,
    pub subtitle: Vec<Span>,
    /// At most [`MAX_HEADER_ACTIONS`].
    pub actions: Vec<HeaderAction>,
    /// At most [`MAX_HEADER_MENU`].
    pub menu: Vec<MenuItem>,
    /// When set, the host Pop out button sends `Click(this)`.
    pub pop_out: Option<NodeId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderAction {
    pub id: NodeId,
    pub label: String,
    pub icon: Option<String>,
    pub look: ButtonLook,
    pub disabled: bool,
    pub icon_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: NodeId,
    pub label: String,
    pub icon: Option<String>,
    pub danger: bool,
    pub disabled: bool,
    pub note: Option<String>,
    pub separator_before: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatBlock {
    pub label: String,
    pub value: String,
    pub note: Option<String>,
}

/// `value` in 0.0 to 1.0; `None` is indeterminate.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressBlock {
    pub value: Option<f32>,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadgeBlock {
    pub text: String,
    pub tone: Tone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarBlock {
    pub name: String,
    pub url: Option<String>,
}

/// `src` is a bundled `assets/` path, an https URL on a granted host, or
/// `view:<key>` for bytes the plugin set with `ui.set-image`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBlock {
    pub src: String,
    pub alt: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconBlock {
    pub name: String,
    pub label: String,
    pub tone: Option<Tone>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextInput {
    pub label: String,
    pub value: String,
    pub placeholder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectInput {
    pub label: String,
    pub options: Vec<Choice>,
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleInput {
    pub label: String,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ButtonBlock {
    pub label: String,
    pub look: ButtonLook,
    pub disabled: bool,
}

/// Drawn and searched by the host; the plugin gets only the picked id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picker {
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalloutBlock {
    pub tone: Tone,
    pub title: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyBlock {
    pub title: String,
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeKind {
    // Layout.
    Column,
    Row,
    /// Number of columns.
    Grid(u8),
    Card,
    Divider,
    Spacer,
    /// Tab labels; child i is the body of tab i, and one more last child
    /// is drawn at the right end of the tab row.
    Tabs(Vec<String>),
    /// Main plus side: exactly two children.
    Split(SplitBlock),
    // Text.
    Heading(String),
    Text(Vec<Span>),
    Label(String),
    Caption(String),
    Code(CodeBlock),
    Diff(DiffBlock),
    // Data.
    Table(TableBlock),
    List(ListBlock),
    Tree(TreeBlock),
    Stat(StatBlock),
    Progress(ProgressBlock),
    Badge(BadgeBlock),
    Chip(String),
    Avatar(AvatarBlock),
    Image(ImageBlock),
    Icon(IconBlock),
    // Input.
    Input(TextInput),
    Textarea(TextInput),
    Select(SelectInput),
    Checkbox(ToggleInput),
    Switch(ToggleInput),
    Segmented(SelectInput),
    Button(ButtonBlock),
    Form,
    ConversationPicker(Picker),
    UserPicker(Picker),
    // Feedback.
    Callout(CalloutBlock),
    Empty(EmptyBlock),
    Spinner,
    Skeleton,
}

/// `parent` is the index of the parent node; `None` only for node 0.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: Option<NodeId>,
    pub parent: Option<u32>,
    pub kind: NodeKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewTree {
    pub nodes: Vec<Node>,
    pub header: Option<HeaderSpec>,
}

/// A picked conversation or person: the id with its workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub workspace: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValue {
    Text(String),
    Toggle(bool),
    Choice(String),
    Conversation(Target),
    User(Target),
}

/// What the user did in a view, delivered to the plugin's `views` export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewEvent {
    Click(NodeId),
    Change {
        node: NodeId,
        value: FieldValue,
    },
    /// A button inside a form was pressed. `values` holds the form's fields
    /// in tree order and then, last, the pressed button as
    /// `(its id, FieldValue::Toggle(true))`: a form with several buttons
    /// tells them apart by it.
    Submit {
        form: NodeId,
        values: Vec<(NodeId, FieldValue)>,
    },
    /// A table row or list item was selected.
    Select {
        node: NodeId,
        index: u32,
    },
    Tab {
        node: NodeId,
        index: u32,
    },
    /// An expandable tree entry was opened.
    Expand {
        node: NodeId,
        index: u32,
    },
    /// A tree entry's check box was toggled.
    Check {
        node: NodeId,
        index: u32,
        checked: bool,
    },
    /// A table or list with `load_more` reached its end.
    LoadMore(NodeId),
    /// A `ui.refresh-after` request came due.
    Refresh,
    Closed,
    PoppedOut,
}
