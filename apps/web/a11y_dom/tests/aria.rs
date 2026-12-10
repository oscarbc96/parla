//! ARIA validity: whatever the tree holds, the page it becomes follows the
//! rules a checker such as axe enforces.

use a11y_dom::{Mirror, apply};
use accesskit::{Role, Toggled};
use proptest::prelude::*;

use crate::support::{El, FakeDom, n, tree};

const ALLOWED_ON_GENERIC: &[&str] = &["aria-hidden", "aria-live", "aria-busy"];

fn page_of(update: accesskit::TreeUpdate) -> FakeDom {
    let mut page = FakeDom::default();
    apply(&Mirror::new().update(update, 1.0), &mut page);
    page
}

#[test]
fn a_checkbox_always_states_whether_it_is_checked() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::CheckBox).label("Mute"),
        ],
    ));
    assert_eq!(page.els[&2].attrs["aria-checked"], "false");
}

#[test]
fn a_mixed_checkbox_says_mixed() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::CheckBox)
                .label("All")
                .with(|n| n.set_toggled(Toggled::Mixed)),
        ],
    ));
    assert_eq!(page.els[&2].attrs["aria-checked"], "mixed");
}

#[test]
fn a_slider_always_has_a_value_and_a_heading_a_level() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2, 3]),
            n(2, Role::Slider).label("Volume"),
            n(3, Role::Heading).label("Today"),
        ],
    ));
    assert_eq!(page.els[&2].attrs["aria-valuenow"], "0");
    assert_eq!(page.els[&3].attrs["aria-level"], "2");
}

#[test]
fn a_combobox_always_states_expanded() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::ComboBox).label("Pick"),
        ],
    ));
    assert_eq!(page.els[&2].attrs["aria-expanded"], "false");
}

#[test]
fn a_list_item_outside_a_list_is_generic() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::ListItem).label("row"),
        ],
    ));
    assert_eq!(page.els[&2].role, None);
    assert_eq!(page.els[&2].text.as_deref(), Some("row"));
}

#[test]
fn a_list_item_under_a_roleless_wrapper_in_a_list_keeps_its_role() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::List).label("l").kids(&[3]),
            n(3, Role::GenericContainer).kids(&[4]),
            n(4, Role::ListItem).label("row"),
        ],
    ));
    assert_eq!(page.els[&4].role, Some("listitem"));
}

#[test]
fn an_unnamed_image_is_hidden() {
    let page = page_of(tree(
        1,
        vec![n(1, Role::Window).kids(&[2]), n(2, Role::Image)],
    ));
    assert_eq!(page.els[&2].role, None);
    assert_eq!(page.els[&2].attrs["aria-hidden"], "true");
}

#[test]
fn a_password_value_is_never_mirrored() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::PasswordInput).label("Password").value("hunter2"),
        ],
    ));
    assert_eq!(page.els[&2].text, None);
    assert!(!format!("{:?}", page.els[&2]).contains("hunter2"));
}

#[test]
fn a_text_field_mirrors_its_value_and_placeholder() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::TextInput)
                .label("Name")
                .value("Ada")
                .with(|n| n.set_placeholder("Your name")),
        ],
    ));
    assert_eq!(page.els[&2].text.as_deref(), Some("Ada"));
    assert_eq!(page.els[&2].attrs["aria-placeholder"], "Your name");
}

#[test]
fn a_named_container_with_children_becomes_a_group_not_a_labelled_generic() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::GenericContainer).label("Toolbar").kids(&[3]),
            n(3, Role::Button).label("Bold"),
        ],
    ));
    assert_eq!(page.els[&2].role, Some("group"));
}

/// The roles the property test draws from.
const ROLES: &[Role] = &[
    Role::GenericContainer,
    Role::Button,
    Role::Link,
    Role::CheckBox,
    Role::Switch,
    Role::RadioButton,
    Role::Tab,
    Role::TabList,
    Role::Menu,
    Role::MenuItem,
    Role::List,
    Role::ListItem,
    Role::ListBox,
    Role::ListBoxOption,
    Role::Heading,
    Role::Slider,
    Role::ProgressIndicator,
    Role::ComboBox,
    Role::TextInput,
    Role::PasswordInput,
    Role::Image,
    Role::TextRun,
    Role::Label,
    Role::Status,
    Role::Alert,
    Role::Row,
    Role::Cell,
    Role::Table,
    Role::Group,
    Role::Dialog,
];

#[derive(Clone, Debug)]
pub struct Spec {
    pub parent: usize,
    pub role: usize,
    pub label: u8,
    pub toggled: u8,
    pub selected: bool,
    pub disabled: bool,
    pub level: u8,
    pub bounds: bool,
}

pub fn spec() -> impl Strategy<Value = Spec> {
    (
        0..64usize,
        0..ROLES.len(),
        0..4u8,
        0..4u8,
        any::<bool>(),
        any::<bool>(),
        0..8u8,
        any::<bool>(),
    )
        .prop_map(
            |(parent, role, label, toggled, selected, disabled, level, bounds)| Spec {
                parent,
                role,
                label,
                toggled,
                selected,
                disabled,
                level,
                bounds,
            },
        )
}

/// Node `i` has id `i + 1`; the first is the window; every other node hangs
/// under an earlier one.
pub fn build(specs: &[Spec]) -> accesskit::TreeUpdate {
    let count = specs.len() + 1;
    let mut kids: Vec<Vec<u64>> = vec![Vec::new(); count];
    for (i, s) in specs.iter().enumerate() {
        let node = i + 1;
        kids[s.parent % node].push(node as u64 + 1);
    }
    let mut nodes = vec![n(1, Role::Window).label("App").kids(&kids[0])];
    for (i, s) in specs.iter().enumerate() {
        let id = i as u64 + 2;
        let label = ["", "alpha", "beta", "gamma"][s.label as usize];
        let mut node = n(id, ROLES[s.role]).kids(&kids[i + 1]).with(|node| {
            if !label.is_empty() {
                node.set_label(label);
            }
            match s.toggled {
                1 => node.set_toggled(Toggled::False),
                2 => node.set_toggled(Toggled::True),
                3 => node.set_toggled(Toggled::Mixed),
                _ => {}
            }
            if s.selected {
                node.set_selected(true);
            }
            if s.disabled {
                node.set_disabled();
            }
            if s.level > 0 {
                node.set_level(s.level as usize);
            }
        });
        if s.bounds {
            let x = (id * 3 % 50) as f64 * 4.0;
            node = node.bounds(x, x, x + 40.0, x + 20.0);
        }
        nodes.push(node);
    }
    tree(1, nodes)
}

fn check_page(page: &FakeDom) {
    fn walk(page: &FakeDom, id: u64, ancestors: &mut Vec<Option<&'static str>>) {
        let e: &El = &page.els[&id];
        match e.role {
            None => {
                for name in e.attrs.keys() {
                    assert!(
                        ALLOWED_ON_GENERIC.contains(name),
                        "{name} on a roleless element: {e:?}"
                    );
                }
                assert!(!e.attrs.contains_key("aria-label"));
            }
            Some(role) => {
                match role {
                    "checkbox" | "switch" | "radio" | "menuitemcheckbox" => {
                        assert!(
                            ["true", "false", "mixed"].contains(&e.attrs["aria-checked"].as_str())
                        );
                    }
                    "slider" | "meter" => assert!(e.attrs.contains_key("aria-valuenow")),
                    "heading" => {
                        let level: u8 = e.attrs["aria-level"].parse().unwrap();
                        assert!((1..=6).contains(&level));
                    }
                    "combobox" => assert!(e.attrs.contains_key("aria-expanded")),
                    "img" => assert!(e.attrs.contains_key("aria-label")),
                    _ => {}
                }
                let need = a11y_dom::roles::required_parents(role);
                if !need.is_empty() {
                    let parent = ancestors.iter().rev().flatten().next();
                    assert!(
                        parent.is_some_and(|p| need.contains(p)),
                        "{role} under {parent:?}"
                    );
                }
            }
        }
        if let Some(label) = e.attrs.get("aria-label") {
            assert!(!label.is_empty());
        }
        if !e.children.is_empty() {
            assert!(e.text.is_none(), "text and children on {e:?}");
        }
        for name in e.attrs.keys() {
            assert!(name.starts_with("aria-"), "{name}");
        }
        ancestors.push(e.role);
        for c in &e.children {
            walk(page, *c, ancestors);
        }
        ancestors.pop();
    }
    if let Some(root) = page.root {
        walk(page, root, &mut Vec::new());
    }
}

proptest! {
    #[test]
    fn every_built_page_is_valid_aria(specs in proptest::collection::vec(spec(), 0..40)) {
        check_page(&page_of(build(&specs)));
    }
}

#[test]
fn a_text_box_with_children_shows_its_children_not_its_value() {
    let page = page_of(tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::TextInput)
                .label("Message")
                .value("hi")
                .kids(&[3]),
            n(3, Role::TextRun).value("hi"),
        ],
    ));
    assert_eq!(page.els[&2].text, None);
    assert_eq!(page.els[&2].children, [3]);
    assert_eq!(page.els[&3].text.as_deref(), Some("hi"));
}
