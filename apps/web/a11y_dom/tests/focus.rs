//! Keyboard focus and the hidden text input: what the core tells the page
//! when the tree's focus moves, and how the text input is named.

use a11y_dom::{Mirror, Op, apply};
use accesskit::{Action, Role};

use crate::support::{FakeDom, Input, lines, n, tree, tree_focused};

fn focusable(node: &mut accesskit::Node) {
    node.add_action(Action::Focus);
}

/// A window with two focusable buttons and a multiline message box.
fn form(focus: u64) -> accesskit::TreeUpdate {
    tree_focused(
        1,
        focus,
        vec![
            n(1, Role::Window).label("Parla").kids(&[2, 3, 4]),
            n(2, Role::Button).label("Send").with(focusable),
            n(3, Role::Button).label("Cancel").with(focusable),
            n(4, Role::MultilineTextInput)
                .label("Message")
                .with(|node| {
                    node.set_placeholder("Write a message");
                    focusable(node);
                }),
        ],
    )
}

#[test]
fn a_focusable_node_can_take_focus_without_joining_the_tab_order() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(form(1), 1.0));
    for id in [2, 3, 4] {
        assert!(
            ops.contains(&format!("attr {id} tabindex=\"-1\"")),
            "{ops:?}"
        );
    }
    assert!(
        !ops.iter().any(|l| l.starts_with("attr 1 tabindex")),
        "{ops:?}"
    );
}

#[test]
fn the_first_frame_with_focus_on_the_window_moves_no_focus() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(form(1), 1.0));
    assert!(!ops.iter().any(|l| l.starts_with("focus")), "{ops:?}");
}

#[test]
fn focus_moving_to_a_button_is_one_focus_operation() {
    let mut m = Mirror::new();
    m.update(form(1), 1.0);
    assert_eq!(lines(&m.update(form(2), 1.0)), ["focus 2"]);
    assert_eq!(lines(&m.update(form(3), 1.0)), ["focus 3"]);
}

#[test]
fn focus_staying_put_costs_nothing() {
    let mut m = Mirror::new();
    m.update(form(2), 1.0);
    assert!(m.update(form(2), 1.0).is_empty());
}

#[test]
fn focus_leaving_every_control_gives_it_back_to_the_text_input() {
    let mut m = Mirror::new();
    m.update(form(2), 1.0);
    assert_eq!(lines(&m.update(form(1), 1.0)), ["focus -"]);
}

#[test]
fn focus_in_the_page_is_applied_to_the_page() {
    let mut m = Mirror::new();
    let mut page = FakeDom::default();
    apply(&m.update(form(2), 1.0), &mut page);
    assert_eq!(page.focus, Some(2));
    apply(&m.update(form(3), 1.0), &mut page);
    assert_eq!(page.focus, Some(3));
}

#[test]
fn focus_comes_after_the_element_exists() {
    let mut m = Mirror::new();
    let ops = m.update(form(2), 1.0);
    let create = ops
        .iter()
        .position(|o| matches!(o, Op::Create { id: 2, .. }))
        .unwrap();
    let focus = ops
        .iter()
        .position(|o| matches!(o, Op::Focus { .. }))
        .unwrap();
    assert!(create < focus);
}

#[test]
fn an_idle_text_input_is_named_by_the_window_title() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(form(1), 1.0));
    assert!(
        ops.contains(&"input \"Parla\" - single".to_owned()),
        "{ops:?}"
    );
    let mut page = FakeDom::default();
    apply(&Mirror::new().update(form(1), 1.0), &mut page);
    assert_eq!(
        page.input,
        Some(Input {
            name: "Parla".into(),
            placeholder: None,
            multiline: false
        })
    );
}

#[test]
fn a_focused_text_field_names_the_text_input_and_hides_its_own_element() {
    let mut m = Mirror::new();
    m.update(form(1), 1.0);
    let ops = lines(&m.update(form(4), 1.0));
    assert_eq!(
        ops,
        [
            "attr 4 aria-hidden=\"true\"",
            "input \"Message\" \"Write a message\" multi",
            "focus -",
        ]
    );
}

#[test]
fn leaving_the_text_field_restores_its_element_and_the_idle_name() {
    let mut m = Mirror::new();
    m.update(form(4), 1.0);
    let ops = lines(&m.update(form(2), 1.0));
    assert_eq!(
        ops,
        [
            "unattr 4 aria-hidden",
            "input \"Parla\" - single",
            "focus 2",
        ]
    );
}

#[test]
fn moving_between_text_fields_renames_the_input_only() {
    let two = |focus: u64| {
        tree_focused(
            1,
            focus,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2, 3]),
                n(2, Role::TextInput).label("Search").with(focusable),
                n(3, Role::TextInput).with(focusable),
            ],
        )
    };
    let mut m = Mirror::new();
    m.update(two(2), 1.0);
    let ops = lines(&m.update(two(3), 1.0));
    // No label and no placeholder: the window title names it. The input is
    // renamed first, then focused again so the reader announces the new name.
    assert_eq!(
        ops,
        [
            "unattr 2 aria-hidden",
            "attr 3 aria-hidden=\"true\"",
            "input \"Parla\" - single",
            "refocus",
        ]
    );
}

#[test]
fn a_text_field_with_no_label_is_named_by_its_placeholder() {
    let mut m = Mirror::new();
    let ops = m.update(
        tree_focused(
            1,
            2,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::TextInput).with(|node| {
                    node.set_placeholder("Search");
                    focusable(node);
                }),
            ],
        ),
        1.0,
    );
    assert!(lines(&ops).contains(&"input \"Search\" \"Search\" single".to_owned()));
}

#[test]
fn a_changed_label_on_the_focused_field_renames_the_input() {
    let field = |label: &str| {
        tree_focused(
            1,
            2,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::TextInput).label(label).with(focusable),
            ],
        )
    };
    let mut m = Mirror::new();
    m.update(field("Reply"), 1.0);
    let ops = lines(&m.update(field("Reply to Ana"), 1.0));
    assert!(
        ops.contains(&"input \"Reply to Ana\" - single".to_owned()),
        "{ops:?}"
    );
}

#[test]
fn a_password_field_is_labelled_and_focused_like_any_other() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(
        tree_focused(
            1,
            2,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::PasswordInput).label("Token").with(focusable),
            ],
        ),
        1.0,
    ));
    assert!(
        ops.contains(&"input \"Token\" - single".to_owned()),
        "{ops:?}"
    );
    assert!(ops.contains(&"focus -".to_owned()), "{ops:?}");
}

#[test]
fn an_unchanged_frame_with_focus_has_no_operations() {
    let mut m = Mirror::new();
    m.update(form(4), 1.0);
    assert!(m.update(form(4), 1.0).is_empty());
}

#[test]
fn removing_the_focused_node_gives_focus_back_to_the_text_input() {
    let mut m = Mirror::new();
    m.update(form(2), 1.0);
    let only_text = tree_focused(
        1,
        1,
        vec![
            n(1, Role::Window).label("Parla").kids(&[4]),
            n(4, Role::MultilineTextInput)
                .label("Message")
                .with(focusable),
        ],
    );
    let ops = lines(&m.update(only_text, 1.0));
    assert!(ops.contains(&"focus -".to_owned()), "{ops:?}");
}

fn rows(first: u64, count: u64) -> accesskit::TreeUpdate {
    let ids: Vec<u64> = (first..first + count).collect();
    let mut nodes = vec![
        n(1, Role::Window).label("Parla").kids(&[2]),
        n(2, Role::List).label("Messages").kids(&ids),
    ];
    for r in &ids {
        // The viewport shows rows from `first`, so every box moves on scroll.
        let y = (*r - first) as f64 * 40.0;
        nodes.push(n(*r, Role::ListItem).label(&format!("row {r}")).bounds(
            0.0,
            y,
            300.0,
            y + 40.0,
        ));
    }
    tree(1, nodes)
}

fn count(ops: &[Op], f: impl Fn(&Op) -> bool) -> usize {
    ops.iter().filter(|o| f(o)).count()
}

#[test]
fn scrolling_costs_the_rows_that_enter_and_leave_plus_one_move_per_visible_row() {
    let visible = 24;
    for by in [1_u64, 3, 8] {
        let mut m = Mirror::new();
        m.update(rows(1000, visible), 1.0);
        let ops = m.update(rows(1000 + by, visible), 1.0);
        let created = count(&ops, |o| matches!(o, Op::Create { .. }));
        let removed = count(&ops, |o| matches!(o, Op::Remove { .. }));
        let moved = count(&ops, |o| matches!(o, Op::SetRect { .. }));
        assert_eq!(created as u64, by, "rows entering");
        assert_eq!(removed as u64, by, "rows leaving");
        // The new rows get their box with the create; the rest move once.
        assert_eq!(moved as u64, visible, "one position write per visible row");
        // Everything else is a fixed handful per entering row, never per
        // visible row: role, label, plus one child list write.
        let other = ops.len() - moved - created - removed;
        assert!(other as u64 <= 2 * by + 1, "{by}: {other} other operations");
    }
}

#[test]
fn scrolling_costs_nothing_more_in_a_long_list() {
    let cost = |visible: u64| {
        let mut m = Mirror::new();
        m.update(rows(5000, visible), 1.0);
        m.update(rows(5001, visible), 1.0).len() as u64
    };
    // Twice the rows on screen: twice the position writes, the same single
    // row in and out.
    let (small, big) = (cost(10), cost(20));
    assert_eq!(big - small, 10);
}

fn hidden(node: &mut accesskit::Node) {
    node.set_hidden();
}

#[test]
fn a_hidden_focused_control_is_never_focused() {
    let mut m = Mirror::new();
    let tree = |hide_parent: bool| {
        tree_focused(
            1,
            3,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::Group).label("Bar").kids(&[3]).with(move |node| {
                    if hide_parent {
                        hidden(node)
                    }
                }),
                n(3, Role::Button).label("Hidden").with(focusable),
            ],
        )
    };
    let ops = lines(&m.update(tree(true), 1.0));
    assert!(!ops.iter().any(|l| l.starts_with("focus ")), "{ops:?}");
    // It shows again: the next frame focuses it.
    assert_eq!(
        lines(&m.update(tree(false), 1.0)).last().unwrap(),
        "focus 3"
    );
}

#[test]
fn a_page_that_lost_the_element_is_retried_on_the_next_change_not_every_frame() {
    let mut m = Mirror::new();
    m.update(form(1), 1.0);
    assert_eq!(lines(&m.update(form(2), 1.0)), ["focus 2"]);
    m.focus_failed(2);
    assert!(m.update(form(2), 1.0).is_empty());
    let mut other = form(2);
    other.nodes[2].1.set_label("Cancel now");
    let ops = lines(&m.update(other, 1.0));
    assert!(ops.contains(&"focus 2".to_owned()), "{ops:?}");
}

#[test]
fn focus_lost_by_a_move_the_page_made_is_set_again_by_the_next_frame() {
    let mut m = Mirror::new();
    m.update(form(2), 1.0);
    m.focus_lost();
    assert_eq!(lines(&m.update(form(2), 1.0)), ["focus 2"]);
    assert!(m.update(form(2), 1.0).is_empty());
}

#[test]
fn only_a_real_text_field_is_one() {
    let mut m = Mirror::new();
    m.update(
        tree(
            1,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2, 3, 4, 5]),
                n(2, Role::TextInput).label("a"),
                n(3, Role::ComboBox).label("b"),
                n(4, Role::EditableComboBox).label("c"),
                n(5, Role::Button).label("d"),
            ],
        ),
        1.0,
    );
    assert!(m.is_text_field(2));
    assert!(!m.is_text_field(3), "a select is a control");
    assert!(m.is_text_field(4));
    assert!(!m.is_text_field(5));
    assert!(!m.is_text_field(99));
}

#[test]
fn a_select_style_combobox_keeps_its_own_element_and_focus() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(
        tree_focused(
            1,
            2,
            vec![
                n(1, Role::Window).label("Parla").kids(&[2]),
                n(2, Role::ComboBox).label("Sort").with(focusable),
            ],
        ),
        1.0,
    ));
    assert!(ops.contains(&"focus 2".to_owned()), "{ops:?}");
    assert!(!ops.iter().any(|l| l.contains("aria-hidden")), "{ops:?}");
}

fn field(role: Role, f: impl FnOnce(&mut accesskit::Node)) -> accesskit::TreeUpdate {
    tree_focused(
        1,
        2,
        vec![
            n(1, Role::Window).label("Parla").kids(&[2]),
            n(2, role).label("Find").with(focusable).with(f),
        ],
    )
}

fn input_line(ops: &[String]) -> String {
    ops.iter()
        .find(|l| l.starts_with("input"))
        .cloned()
        .unwrap_or_default()
}

#[test]
fn the_text_input_speaks_as_the_field_it_stands_in_for() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(field(Role::SearchInput, |_| {}), 1.0));
    assert!(input_line(&ops).contains("role=\"searchbox\""), "{ops:?}");

    let mut m = Mirror::new();
    let ops = lines(&m.update(
        field(Role::EditableComboBox, |node| node.set_expanded(true)),
        1.0,
    ));
    let line = input_line(&ops);
    assert!(line.contains("role=\"combobox\""), "{line}");
    assert!(line.contains("aria-expanded=\"true\""), "{line}");

    let mut m = Mirror::new();
    let ops = lines(&m.update(
        field(Role::TextInput, |node| {
            node.set_description("At least 3 letters");
            node.set_required();
            node.set_invalid(accesskit::Invalid::True);
            node.set_read_only();
        }),
        1.0,
    ));
    let line = input_line(&ops);
    for want in [
        "aria-description=\"At least 3 letters\"",
        "aria-required=\"true\"",
        "aria-invalid=\"true\"",
        "aria-readonly=\"true\"",
    ] {
        assert!(line.contains(want), "{want} in {line}");
    }
    assert!(
        !line.contains("role="),
        "a plain textbox keeps its role: {line}"
    );
}

#[test]
fn the_extra_speech_is_cleared_when_the_focus_moves_on() {
    let mut m = Mirror::new();
    let mut page = FakeDom::default();
    apply(
        &m.update(field(Role::SearchInput, |n| n.set_required()), 1.0),
        &mut page,
    );
    assert!(!page.input_extra.is_empty());
    let mut idle = form(1);
    idle.nodes.truncate(4);
    apply(&m.update(idle, 1.0), &mut page);
    assert!(page.input_extra.is_empty(), "{:?}", page.input_extra);
}

#[test]
fn a_password_field_never_puts_its_value_on_the_text_input() {
    let mut m = Mirror::new();
    let ops = lines(&m.update(
        field(Role::PasswordInput, |node| node.set_value("hunter2")),
        1.0,
    ));
    assert!(!ops.iter().any(|l| l.contains("hunter2")), "{ops:?}");
}

/// Rows a keyboard can reach, with the tree's focus on `focus`.
fn focusable_rows(first: u64, count: u64, focus: u64) -> accesskit::TreeUpdate {
    let mut update = rows(first, count);
    for (id, node) in &mut update.nodes {
        if id.0 > 2 {
            node.add_action(Action::Focus);
        }
    }
    update.focus = accesskit::NodeId(focus);
    update
}

#[test]
fn scrolling_focusable_rows_costs_the_same_plus_one_attribute_per_entering_row() {
    let visible = 24;
    for by in [1_u64, 3, 8] {
        let mut m = Mirror::new();
        m.update(focusable_rows(1000, visible, 1000 + visible - 1), 1.0);
        let plain = {
            let mut p = Mirror::new();
            p.update(rows(1000, visible), 1.0);
            p.update(rows(1000 + by, visible), 1.0).len()
        };
        let ops = m.update(focusable_rows(1000 + by, visible, 1000 + visible - 1), 1.0);
        // Focus stays on a row that stays: no focus operation, and the extra
        // cost is the one `tabindex` write of each row that enters.
        assert!(
            !ops.iter().any(|o| matches!(o, Op::Focus { .. })),
            "{ops:?}"
        );
        assert_eq!(ops.len(), plain + by as usize, "scrolling by {by}");
    }
}

#[test]
fn a_focused_row_scrolling_out_of_the_viewport_costs_one_focus_operation() {
    let visible = 24;
    for by in [1_u64, 3, 8] {
        let mut m = Mirror::new();
        m.update(focusable_rows(1000, visible, 1000), 1.0);
        let stays = m.update(focusable_rows(1000, visible, 1000), 1.0);
        assert!(stays.is_empty());
        // The row leaves the tree; GPUI's focus falls back to the window.
        let ops = m.update(focusable_rows(1000 + by, visible, 1), 1.0);
        let focus = count(&ops, |o| matches!(o, Op::Focus { .. }));
        assert_eq!(focus, 1, "{ops:?}");
        let mut baseline = Mirror::new();
        baseline.update(focusable_rows(1000, visible, 1), 1.0);
        let base = baseline
            .update(focusable_rows(1000 + by, visible, 1), 1.0)
            .len();
        // The only extra work is the one operation giving focus back, and the
        // refocus of the text input costs nothing per visible row.
        assert_eq!(ops.len(), base + 1, "scrolling by {by}");
    }
}
