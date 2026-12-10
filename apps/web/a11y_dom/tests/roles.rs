//! The role table: every mapping the components rely on, pinned.

use a11y_dom::roles::{Mapping, aria_role, mapping, required_parents};
use accesskit::Role;

#[test]
fn widget_roles_map_to_their_aria_role() {
    let table = [
        (Role::Button, "button"),
        (Role::DefaultButton, "button"),
        (Role::Link, "link"),
        (Role::CheckBox, "checkbox"),
        (Role::Switch, "switch"),
        (Role::RadioButton, "radio"),
        (Role::RadioGroup, "radiogroup"),
        (Role::Tab, "tab"),
        (Role::TabList, "tablist"),
        (Role::TabPanel, "tabpanel"),
        (Role::Menu, "menu"),
        (Role::MenuItem, "menuitem"),
        (Role::MenuItemCheckBox, "menuitemcheckbox"),
        (Role::MenuItemRadio, "menuitemradio"),
        (Role::Dialog, "dialog"),
        (Role::AlertDialog, "alertdialog"),
        (Role::Alert, "alert"),
        (Role::Status, "status"),
        (Role::List, "list"),
        (Role::ListItem, "listitem"),
        (Role::ListBox, "listbox"),
        (Role::ListBoxOption, "option"),
        (Role::Heading, "heading"),
        (Role::Slider, "slider"),
        (Role::Meter, "meter"),
        (Role::ProgressIndicator, "progressbar"),
        (Role::ComboBox, "combobox"),
        (Role::TextInput, "textbox"),
        (Role::MultilineTextInput, "textbox"),
        (Role::PasswordInput, "textbox"),
        (Role::SearchInput, "searchbox"),
        (Role::Image, "img"),
        (Role::Toolbar, "toolbar"),
        (Role::TreeItem, "treeitem"),
        (Role::Main, "main"),
        (Role::Navigation, "navigation"),
        (Role::Banner, "banner"),
        (Role::Complementary, "complementary"),
        (Role::ContentInfo, "contentinfo"),
        (Role::Region, "region"),
        (Role::Search, "search"),
        (Role::Group, "group"),
    ];
    for (role, aria) in table {
        assert_eq!(aria_role(role), Some(aria), "{role:?}");
    }
}

#[test]
fn text_and_containers_have_no_role() {
    assert_eq!(mapping(Role::TextRun), Mapping::Inline);
    assert_eq!(mapping(Role::Label), Mapping::Inline);
    for role in [
        Role::GenericContainer,
        Role::Pane,
        Role::Window,
        Role::Unknown,
        Role::ScrollView,
    ] {
        assert_eq!(mapping(role), Mapping::Generic, "{role:?}");
    }
}

#[test]
fn item_roles_name_the_parents_they_need() {
    assert_eq!(required_parents("listitem"), ["list"]);
    assert_eq!(required_parents("tab"), ["tablist"]);
    assert_eq!(required_parents("option"), ["listbox", "group"]);
    assert_eq!(required_parents("cell"), ["row"]);
    assert!(required_parents("button").is_empty());
}
