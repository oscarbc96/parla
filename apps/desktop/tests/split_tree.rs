//! The split view's pane tree (`docs/design/split-panes.md`, "The tree").

use parla::split::{Axis, Closed, Dir, DividerId, Full, MAX_PANES, Node, PaneId, Rect, Size, Tree};

const AREA: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1600.0,
    height: 1000.0,
};
const MIN: Size = Size {
    width: 320.0,
    height: 240.0,
};

fn ids(tree: &Tree) -> Vec<PaneId> {
    tree.leaves().collect()
}

fn ratio(tree: &Tree) -> f32 {
    match tree.root() {
        Node::Split { ratio, .. } => *ratio,
        Node::Leaf(_) => panic!("not split"),
    }
}

/// Two columns, each split in two rows: `[top left, bottom left, top right, bottom right]`.
fn grid() -> (Tree, [PaneId; 4]) {
    let mut tree = Tree::new();
    let top_left = tree.focused();
    let top_right = tree.split(Axis::Row).unwrap();
    let bottom_right = tree.split(Axis::Column).unwrap();
    assert!(tree.focus(top_left));
    let bottom_left = tree.split(Axis::Column).unwrap();
    (tree, [top_left, bottom_left, top_right, bottom_right])
}

#[test]
fn a_new_tree_has_one_focused_pane() {
    let tree = Tree::new();
    assert_eq!(ids(&tree), [tree.focused()]);
    assert_eq!(tree.zoomed(), None);
}

#[test]
fn split_focuses_the_new_pane_and_keeps_reading_order() {
    let (tree, panes) = grid();
    assert_eq!(ids(&tree), panes);
    assert_eq!(tree.focused(), panes[1]);
}

#[test]
fn split_fails_at_the_cap() {
    let (mut tree, _) = grid();
    assert_eq!(MAX_PANES, 4);
    let before = tree.clone();
    assert_eq!(tree.split(Axis::Row), Err(Full));
    assert_eq!(tree, before);
}

#[test]
fn closed_ids_are_not_reused() {
    let mut tree = Tree::new();
    let second = tree.split(Axis::Row).unwrap();
    tree.close(second);
    assert_ne!(tree.split(Axis::Row).unwrap(), second);
}

#[test]
fn close_collapses_to_the_sibling() {
    let mut tree = Tree::new();
    let left = tree.focused();
    let right = tree.split(Axis::Row).unwrap();
    assert_eq!(tree.close(right), Closed::Pane { focused: left });
    assert_eq!(tree.root(), &Node::Leaf(left));
    assert_eq!(tree.focused(), left);
}

#[test]
fn close_gives_the_sibling_subtree_the_whole_area_and_focuses_the_nearest() {
    let (mut tree, [top_left, bottom_left, top_right, bottom_right]) = grid();
    assert!(tree.focus(bottom_left));
    assert_eq!(tree.close(bottom_left), Closed::Pane { focused: top_left });
    assert_eq!(tree.layout(AREA)[&top_left].height, 1000.0);
    assert!(tree.focus(top_left));
    // Both right panes are as near: the one focused last wins.
    assert_eq!(
        tree.close(top_left),
        Closed::Pane {
            focused: bottom_right
        }
    );
    assert_eq!(ids(&tree), [top_right, bottom_right]);
}

#[test]
fn closing_an_unfocused_pane_keeps_the_focus() {
    let (mut tree, [top_left, bottom_left, _, bottom_right]) = grid();
    assert_eq!(
        tree.close(bottom_right),
        Closed::Pane {
            focused: bottom_left
        }
    );
    assert_eq!(tree.focused(), bottom_left);
    assert!(ids(&tree).contains(&top_left));
}

#[test]
fn the_last_pane_and_unknown_panes_are_not_closed() {
    let mut tree = Tree::new();
    let only = tree.focused();
    assert_eq!(tree.close(only), Closed::LastPane);
    let second = tree.split(Axis::Row).unwrap();
    tree.close(second);
    assert_eq!(tree.close(second), Closed::NotFound);
    assert_eq!(ids(&tree), [only]);
    assert!(!tree.focus(second));
}

#[test]
fn neighbour_picks_the_facing_pane() {
    let (tree, [top_left, bottom_left, top_right, bottom_right]) = grid();
    let rects = tree.layout(AREA);
    let go = |from, dir| tree.neighbour(from, dir, &rects);
    assert_eq!(go(top_left, Dir::Right), Some(top_right));
    assert_eq!(go(bottom_left, Dir::Right), Some(bottom_right));
    assert_eq!(go(bottom_right, Dir::Left), Some(bottom_left));
    assert_eq!(go(top_right, Dir::Down), Some(bottom_right));
    assert_eq!(go(bottom_right, Dir::Up), Some(top_right));
    assert_eq!(go(top_left, Dir::Left), None);
    assert_eq!(go(top_left, Dir::Up), None);
}

#[test]
fn neighbour_ties_go_to_the_pane_focused_most_recently() {
    let mut tree = Tree::new();
    let left = tree.focused();
    let top = tree.split(Axis::Row).unwrap();
    let bottom = tree.split(Axis::Column).unwrap();
    let rects = tree.layout(AREA);
    assert!(tree.focus(top));
    assert!(tree.focus(left));
    assert_eq!(tree.neighbour(left, Dir::Right, &rects), Some(top));
    assert!(tree.focus(bottom));
    assert!(tree.focus(left));
    assert_eq!(tree.neighbour(left, Dir::Right, &rects), Some(bottom));
}

#[test]
fn resize_clamps_at_the_minimums() {
    let mut tree = Tree::new();
    tree.split(Axis::Row).unwrap();
    let size = AREA.size();
    assert_eq!(tree.resize(DividerId(0), 0.3, size, MIN), Some(0.3));
    assert_eq!(tree.resize(DividerId(0), 0.0, size, MIN), Some(0.2));
    assert_eq!(tree.resize(DividerId(0), 1.0, size, MIN), Some(0.8));
    assert_eq!(ratio(&tree), 0.8);
}

#[test]
fn resize_counts_the_panes_nested_behind_a_divider() {
    let mut tree = Tree::new();
    tree.split(Axis::Row).unwrap();
    tree.split(Axis::Row).unwrap();
    // The right half is split in two: each of those three panes keeps 320.
    let applied = tree.resize(DividerId(0), 0.9, AREA.size(), MIN).unwrap();
    assert!((applied - 0.6).abs() < 1e-4, "{applied}");
    // Its own divider now has 640 to share: exactly two minimums.
    tree.resize(DividerId(0), 0.5, AREA.size(), MIN).unwrap();
    let applied = tree.resize(DividerId(1), 0.9, AREA.size(), MIN).unwrap();
    assert!((applied - 0.6).abs() < 1e-4, "{applied}");
    // An uneven inner split needs more room on its narrow side. Start below
    // that limit, since a move that changes nothing returns `None`.
    tree.resize(DividerId(0), 0.4, AREA.size(), MIN).unwrap();
    let applied = tree.resize(DividerId(0), 0.9, AREA.size(), MIN).unwrap();
    assert!((applied - 0.5).abs() < 1e-4, "{applied}");
    assert!(
        tree.layout(AREA)
            .values()
            .all(|rect| rect.width >= MIN.width - 0.1)
    );
}

#[test]
fn resize_uses_the_height_for_stacked_panes() {
    let mut tree = Tree::new();
    tree.split(Axis::Column).unwrap();
    assert_eq!(tree.resize(DividerId(0), 0.0, AREA.size(), MIN), Some(0.24));
}

#[test]
fn resize_leaves_the_ratio_when_nothing_fits_or_the_input_is_bad() {
    let mut tree = Tree::new();
    tree.split(Axis::Row).unwrap();
    let narrow = Size {
        width: 500.0,
        height: 1000.0,
    };
    assert_eq!(tree.resize(DividerId(0), 0.7, narrow, MIN), None);
    assert_eq!(tree.resize(DividerId(0), f32::NAN, AREA.size(), MIN), None);
    assert_eq!(tree.resize(DividerId(1), 0.7, AREA.size(), MIN), None);
    assert_eq!(ratio(&tree), 0.5);
}

#[test]
fn equalize_sets_every_ratio_to_half() {
    let mut tree = Tree::new();
    tree.split(Axis::Row).unwrap();
    tree.split(Axis::Column).unwrap();
    let even = tree.clone();
    tree.resize(DividerId(0), 0.3, AREA.size(), MIN).unwrap();
    tree.resize(DividerId(1), 0.3, AREA.size(), MIN).unwrap();
    tree.equalize();
    assert_eq!(tree, even);
}

#[test]
fn json_round_trip() {
    let (mut tree, _) = grid();
    tree.resize(DividerId(0), 0.3, AREA.size(), MIN).unwrap();
    let json = serde_json::to_string(&tree).unwrap();
    let back: Tree = serde_json::from_str(&json).unwrap();
    assert_eq!(back, tree);
}

#[test]
fn json_that_breaks_an_invariant_is_refused() {
    let leaf = |id: u32| format!(r#"{{"leaf":{id}}}"#);
    let split = |ratio: &str, a: String, b: String| {
        format!(r#"{{"split":{{"axis":"row","ratio":{ratio},"first":{a},"second":{b}}}}}"#)
    };
    let tree = |root: String, focused: u32, next: u32| {
        serde_json::from_str::<Tree>(&format!(
            r#"{{"root":{root},"focused":{focused},"next_id":{next}}}"#
        ))
    };
    assert!(tree(split("0.5", leaf(0), leaf(1)), 1, 2).is_ok());
    assert!(
        tree(split("0.5", leaf(0), leaf(0)), 0, 2).is_err(),
        "repeated id"
    );
    assert!(tree(split("0.5", leaf(0), leaf(1)), 7, 2).is_err(), "focus");
    assert!(
        tree(split("0.5", leaf(0), leaf(1)), 0, 1).is_err(),
        "next id"
    );
    assert!(tree(split("1.0", leaf(0), leaf(1)), 0, 2).is_err(), "ratio");
    let five = (1..5).fold(leaf(0), |a, id| split("0.5", a, leaf(id)));
    assert!(tree(five, 0, 5).is_err(), "over the cap");
}
