//! The role table: which ARIA role each AccessKit role becomes, which ARIA
//! attributes that role may carry, and which parent roles it needs.
//!
//! Elements are always `div` or `span` with an ARIA role, never native
//! controls, so Enter and Space are handled once (by GPUI), not twice.

use accesskit::Role;

/// How an AccessKit role appears in the DOM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// An element with this ARIA role.
    Aria(&'static str),
    /// A `div` without a role. It carries text, not `aria-label` (naming is
    /// prohibited on a generic element).
    Generic,
    /// A `span` without a role: a run of text.
    Inline,
}

/// The mapping of `role`.
pub fn mapping(role: Role) -> Mapping {
    use Mapping::{Aria, Generic, Inline};
    match role {
        Role::Button | Role::DefaultButton => Aria("button"),
        Role::Link => Aria("link"),
        Role::CheckBox => Aria("checkbox"),
        Role::Switch => Aria("switch"),
        Role::RadioButton => Aria("radio"),
        Role::RadioGroup => Aria("radiogroup"),
        Role::Tab => Aria("tab"),
        Role::TabList => Aria("tablist"),
        Role::TabPanel => Aria("tabpanel"),
        Role::Menu | Role::MenuListPopup => Aria("menu"),
        Role::MenuBar => Aria("menubar"),
        Role::MenuItem | Role::MenuListOption => Aria("menuitem"),
        Role::MenuItemCheckBox => Aria("menuitemcheckbox"),
        Role::MenuItemRadio => Aria("menuitemradio"),
        Role::Dialog => Aria("dialog"),
        Role::AlertDialog => Aria("alertdialog"),
        Role::Alert => Aria("alert"),
        Role::Status => Aria("status"),
        Role::Log => Aria("log"),
        Role::Timer => Aria("timer"),
        Role::List => Aria("list"),
        Role::ListItem => Aria("listitem"),
        Role::ListBox => Aria("listbox"),
        Role::ListBoxOption => Aria("option"),
        Role::Heading => Aria("heading"),
        Role::Slider => Aria("slider"),
        Role::Meter => Aria("meter"),
        Role::ProgressIndicator => Aria("progressbar"),
        Role::ComboBox | Role::EditableComboBox => Aria("combobox"),
        Role::SearchInput => Aria("searchbox"),
        Role::NumberInput | Role::SpinButton => Aria("spinbutton"),
        Role::TextInput
        | Role::MultilineTextInput
        | Role::PasswordInput
        | Role::EmailInput
        | Role::UrlInput
        | Role::PhoneNumberInput
        | Role::DateInput
        | Role::DateTimeInput
        | Role::WeekInput
        | Role::MonthInput
        | Role::TimeInput => Aria("textbox"),
        Role::Image => Aria("img"),
        Role::Toolbar => Aria("toolbar"),
        Role::Tree => Aria("tree"),
        Role::TreeItem => Aria("treeitem"),
        Role::Table => Aria("table"),
        Role::Grid => Aria("grid"),
        Role::Row => Aria("row"),
        Role::RowGroup => Aria("rowgroup"),
        Role::Cell => Aria("cell"),
        Role::GridCell => Aria("gridcell"),
        Role::RowHeader => Aria("rowheader"),
        Role::ColumnHeader => Aria("columnheader"),
        Role::Group => Aria("group"),
        Role::Article => Aria("article"),
        Role::Banner => Aria("banner"),
        Role::Complementary => Aria("complementary"),
        Role::ContentInfo => Aria("contentinfo"),
        Role::Form => Aria("form"),
        Role::Main => Aria("main"),
        Role::Navigation => Aria("navigation"),
        Role::Region => Aria("region"),
        Role::Search => Aria("search"),
        Role::Tooltip => Aria("tooltip"),
        Role::Document => Aria("document"),
        Role::Figure => Aria("figure"),
        Role::Splitter => Aria("separator"),
        Role::TextRun | Role::Label => Inline,
        _ => Generic,
    }
}

/// The ARIA role of `role`, if it has one.
pub fn aria_role(role: Role) -> Option<&'static str> {
    match mapping(role) {
        Mapping::Aria(r) => Some(r),
        _ => None,
    }
}

/// The parent roles `role` needs. The nearest ancestor that has a role must be
/// one of these, or the element degrades to generic. Empty: no requirement.
pub fn required_parents(aria: &str) -> &'static [&'static str] {
    match aria {
        "listitem" => &["list"],
        "tab" => &["tablist"],
        "menuitem" | "menuitemcheckbox" | "menuitemradio" => &["menu", "menubar", "group"],
        "option" => &["listbox", "group"],
        "treeitem" => &["tree", "group"],
        "row" => &["table", "grid", "treegrid", "rowgroup"],
        "rowgroup" => &["table", "grid", "treegrid"],
        "cell" | "gridcell" | "columnheader" | "rowheader" => &["row"],
        _ => &[],
    }
}

/// Roles whose name comes from their text content, not an attribute.
pub fn names_from_text(mapping: Mapping) -> bool {
    !matches!(mapping, Mapping::Aria(_))
}

/// Roles that take `aria-checked`, and need it.
pub fn takes_checked(aria: &str) -> bool {
    matches!(
        aria,
        "checkbox" | "switch" | "radio" | "menuitemcheckbox" | "menuitemradio"
    )
}

/// Roles that take `aria-selected`.
pub fn takes_selected(aria: &str) -> bool {
    matches!(
        aria,
        "tab" | "option" | "row" | "cell" | "gridcell" | "columnheader" | "rowheader" | "treeitem"
    )
}

/// Roles that take `aria-expanded`.
pub fn takes_expanded(aria: &str) -> bool {
    matches!(
        aria,
        "button"
            | "combobox"
            | "link"
            | "treeitem"
            | "tab"
            | "row"
            | "menuitem"
            | "gridcell"
            | "columnheader"
            | "rowheader"
    )
}

/// Roles that take `aria-disabled`.
pub fn takes_disabled(aria: &str) -> bool {
    matches!(
        aria,
        "button"
            | "checkbox"
            | "combobox"
            | "gridcell"
            | "group"
            | "link"
            | "listbox"
            | "menu"
            | "menubar"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "option"
            | "radio"
            | "radiogroup"
            | "row"
            | "searchbox"
            | "slider"
            | "spinbutton"
            | "switch"
            | "tab"
            | "tablist"
            | "textbox"
            | "toolbar"
            | "tree"
            | "treeitem"
            | "columnheader"
            | "rowheader"
    )
}

/// Roles that take `aria-level`.
pub fn takes_level(aria: &str) -> bool {
    matches!(aria, "heading" | "listitem" | "row" | "treeitem")
}

/// Roles that take `aria-setsize` and `aria-posinset`.
pub fn takes_set(aria: &str) -> bool {
    matches!(
        aria,
        "article"
            | "listitem"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "option"
            | "radio"
            | "row"
            | "tab"
            | "treeitem"
    )
}

/// Roles that take `aria-orientation`.
pub fn takes_orientation(aria: &str) -> bool {
    matches!(
        aria,
        "tablist" | "toolbar" | "listbox" | "menu" | "menubar" | "slider" | "tree" | "separator"
    )
}

/// Roles that take `aria-haspopup`.
pub fn takes_popup(aria: &str) -> bool {
    matches!(
        aria,
        "button" | "combobox" | "link" | "menuitem" | "tab" | "treeitem" | "textbox" | "searchbox"
    )
}

/// Roles that take `aria-valuenow`, `aria-valuemin` and `aria-valuemax`.
pub fn takes_range(aria: &str) -> bool {
    matches!(aria, "slider" | "spinbutton" | "meter" | "progressbar")
}

/// Roles that need `aria-valuenow`.
pub fn needs_value_now(aria: &str) -> bool {
    matches!(aria, "slider" | "meter")
}

/// Roles that are a text field (their value is the element's text).
pub fn is_text_field(aria: &str) -> bool {
    matches!(aria, "textbox" | "searchbox" | "combobox")
}

/// Roles that take `aria-required`, `aria-invalid`.
pub fn takes_form_state(aria: &str) -> bool {
    matches!(
        aria,
        "textbox" | "searchbox" | "combobox" | "listbox" | "radiogroup" | "spinbutton"
    )
}

/// Roles that take `aria-readonly`.
pub fn takes_readonly(aria: &str) -> bool {
    matches!(aria, "textbox" | "searchbox" | "combobox" | "spinbutton")
}

/// Roles that are live regions of their own (the bridge announces them).
pub fn is_live_role(aria: &str) -> Option<bool> {
    match aria {
        "alert" => Some(true),
        "status" | "log" => Some(false),
        _ => None,
    }
}
