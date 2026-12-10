//! Operation goldens: what the core tells the page for each kind of frame.

use a11y_dom::{Mirror, apply};
use accesskit::{Live, Role, Toggled};

use crate::support::{FakeDom, lines, n, tree};

/// A window with a heading and a button, at scale 2 (bounds in device pixels).
fn window(button_label: &str) -> accesskit::TreeUpdate {
    tree(
        1,
        vec![
            n(1, Role::Window).label("Parla").kids(&[2, 3]),
            n(2, Role::Button)
                .label(button_label)
                .bounds(20.0, 40.0, 220.0, 100.0),
            n(3, Role::TextRun).value("Hello"),
        ],
    )
}

#[test]
fn first_build_creates_every_element_then_the_child_lists() {
    let mut m = Mirror::new();
    let ops = m.update(window("Send"), 2.0);
    assert_eq!(
        lines(&ops),
        [
            "create 1 div",
            "role 1 group",
            "attr 1 aria-label=\"Parla\"",
            "create 2 div",
            "role 2 button",
            "attr 2 aria-label=\"Send\"",
            "rect 2 10 20 100 30",
            "create 3 span",
            "root 1",
            "children 1 [2 3]",
            "text 3 \"Hello\"",
            "input \"Parla\" - single",
        ]
    );
}

#[test]
fn a_frame_with_nothing_new_has_no_operations() {
    let mut m = Mirror::new();
    m.update(window("Send"), 2.0);
    assert!(m.update(window("Send"), 2.0).is_empty());
}

#[test]
fn a_label_change_is_one_attribute_write() {
    let mut m = Mirror::new();
    m.update(window("Send"), 2.0);
    let ops = m.update(window("Send now"), 2.0);
    assert_eq!(lines(&ops), ["attr 2 aria-label=\"Send now\""]);
}

#[test]
fn a_new_scale_moves_every_box() {
    let mut m = Mirror::new();
    m.update(window("Send"), 2.0);
    let ops = m.update(window("Send"), 1.0);
    assert_eq!(lines(&ops), ["rect 2 20 40 200 60"]);
}

#[test]
fn a_removed_attribute_is_unset() {
    let mut m = Mirror::new();
    let with = |on: bool| {
        tree(
            1,
            vec![
                n(1, Role::Window).kids(&[2]),
                n(2, Role::Button).label("Mute").with(|node| {
                    if on {
                        node.set_toggled(Toggled::True);
                    }
                }),
            ],
        )
    };
    m.update(with(true), 1.0);
    assert_eq!(
        lines(&m.update(with(false), 1.0)),
        ["unattr 2 aria-pressed"]
    );
}

fn list(rows: &[u64]) -> accesskit::TreeUpdate {
    let mut nodes = vec![
        n(1, Role::Window).kids(&[2]),
        n(2, Role::List).label("Messages").kids(rows),
    ];
    for r in rows {
        nodes.push(n(*r, Role::ListItem).label(&format!("row {r}")).bounds(
            0.0,
            *r as f64 * 10.0,
            100.0,
            *r as f64 * 10.0 + 10.0,
        ));
    }
    tree(1, nodes)
}

#[test]
fn scrolling_a_row_in_and_out_costs_the_row_and_the_moved_boxes() {
    let mut m = Mirror::new();
    m.update(list(&[10, 11, 12]), 1.0);
    let ops = m.update(list(&[11, 12, 13]), 1.0);
    assert_eq!(
        lines(&ops),
        [
            "create 13 div",
            "role 13 listitem",
            "attr 13 aria-label=\"row 13\"",
            "rect 13 0 130 100 10",
            "children 2 [11 12 13]",
            "remove 10",
        ]
    );
}

#[test]
fn a_removed_subtree_is_one_remove() {
    let mut m = Mirror::new();
    let deep = |with: bool| {
        let mut nodes = vec![n(1, Role::Window).kids(if with { &[2] } else { &[] })];
        if with {
            nodes.push(n(2, Role::Group).label("g").kids(&[3]));
            nodes.push(n(3, Role::Group).label("h").kids(&[4]));
            nodes.push(n(4, Role::Button).label("deep"));
        }
        tree(1, nodes)
    };
    m.update(deep(true), 1.0);
    assert_eq!(
        lines(&m.update(deep(false), 1.0)),
        ["children 1 []", "remove 2"]
    );
}

#[test]
fn reordering_children_is_one_child_list_write() {
    let mut m = Mirror::new();
    m.update(list(&[10, 11, 12]), 1.0);
    let ops = m.update(list(&[12, 10, 11]), 1.0);
    assert_eq!(lines(&ops), ["children 2 [12 10 11]"]);
}

fn status(text: &str, role: Role) -> accesskit::TreeUpdate {
    tree(
        1,
        vec![n(1, Role::Window).kids(&[2]), n(2, role).label(text)],
    )
}

#[test]
fn a_changed_status_is_announced_politely() {
    let mut m = Mirror::new();
    m.update(status("Connecting", Role::Status), 1.0);
    let ops = m.update(status("Connected", Role::Status), 1.0);
    assert_eq!(
        lines(&ops),
        [
            "attr 2 aria-label=\"Connected\"",
            "announce polite \"Connected\""
        ]
    );
}

#[test]
fn an_alert_is_announced_assertively_and_kept_quiet_itself() {
    let mut m = Mirror::new();
    m.update(status("", Role::Alert), 1.0);
    let ops = m.update(status("Message failed", Role::Alert), 1.0);
    assert!(lines(&ops).contains(&"announce assertive \"Message failed\"".to_owned()));
    let mut page = FakeDom::default();
    let mut fresh = Mirror::new();
    apply(
        &fresh.update(status("Message failed", Role::Alert), 1.0),
        &mut page,
    );
    assert_eq!(page.els[&2].attrs["aria-live"], "off");
}

#[test]
fn a_status_present_at_the_first_build_is_not_announced() {
    let mut m = Mirror::new();
    let ops = m.update(status("Connected", Role::Status), 1.0);
    assert!(!lines(&ops).iter().any(|l| l.starts_with("announce")));
}

#[test]
fn an_unchanged_status_is_not_announced_again() {
    let mut m = Mirror::new();
    m.update(status("Connected", Role::Status), 1.0);
    let ops = m.update(
        tree(
            1,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::Status).label("Connected"),
            ],
        ),
        1.0,
    );
    assert!(!lines(&ops).iter().any(|l| l.starts_with("announce")));
}

#[test]
fn a_live_property_on_a_plain_node_announces_too() {
    let mut m = Mirror::new();
    let make = |text: &str| {
        tree(
            1,
            vec![
                n(1, Role::Window).kids(&[2]),
                n(2, Role::GenericContainer)
                    .label(text)
                    .with(|n| n.set_live(Live::Assertive)),
            ],
        )
    };
    m.update(make("a"), 1.0);
    assert!(lines(&m.update(make("b"), 1.0)).contains(&"announce assertive \"b\"".to_owned()));
}

#[test]
fn a_node_the_tree_stops_reaching_is_removed() {
    let mut m = Mirror::new();
    m.update(window("Send"), 2.0);
    let only_root = tree(1, vec![n(1, Role::Window).label("Parla")]);
    assert_eq!(
        lines(&m.update(only_root, 2.0)),
        [
            "role 1 -",
            "unattr 1 aria-label",
            "children 1 []",
            "text 1 \"Parla\"",
            "remove 2",
            "remove 3"
        ]
    );
}

#[test]
fn applying_the_operations_builds_the_expected_page() {
    let mut m = Mirror::new();
    let mut page = FakeDom::default();
    apply(&m.update(window("Send"), 2.0), &mut page);
    assert_eq!(
        page.render(),
        "div[group] aria-label=\"Parla\"\n  div[button] aria-label=\"Send\" @10,20 100x30\n  span[-] text=\"Hello\"\n"
    );
}

#[test]
fn a_group_that_loses_its_children_becomes_a_text_leaf() {
    let group = |kids: &[u64]| {
        let mut nodes = vec![
            n(1, Role::Window).kids(&[2]),
            n(2, Role::GenericContainer).label("X").kids(kids),
        ];
        if !kids.is_empty() {
            nodes.push(n(3, Role::Button).label("b"));
        }
        tree(1, nodes)
    };
    let mut m = Mirror::new();
    let mut page = FakeDom::default();
    apply(&m.update(group(&[3]), 1.0), &mut page);
    apply(&m.update(group(&[]), 1.0), &mut page);
    let mut fresh = FakeDom::default();
    apply(&Mirror::new().update(group(&[]), 1.0), &mut fresh);
    assert_eq!(page.render(), fresh.render());
    assert_eq!(page.els[&2].text.as_deref(), Some("X"));
}

fn shared_child(a_kids: &[u64]) -> accesskit::TreeUpdate {
    tree(
        1,
        vec![
            n(1, Role::Window).kids(&[2, 3]),
            n(2, Role::GenericContainer).label("A").kids(a_kids),
            n(3, Role::Button).label("X"),
        ],
    )
}

#[test]
fn a_node_listed_by_two_parents_stays_with_the_first_in_tree_order() {
    let mut m = Mirror::new();
    let mut page = FakeDom::default();
    apply(&m.update(shared_child(&[3]), 1.0), &mut page);
    assert_eq!(page.els[&1].children, [2]);
    assert_eq!(page.els[&2].children, [3]);
    // A drops X: the root, which still lists it, takes it back.
    apply(&m.update(shared_child(&[]), 1.0), &mut page);
    assert_eq!(page.els[&1].children, [2, 3]);
    assert_eq!(page.els[&3].parent, Some(1));
    let mut fresh = FakeDom::default();
    apply(&Mirror::new().update(shared_child(&[]), 1.0), &mut fresh);
    assert_eq!(page.render(), fresh.render());
}
