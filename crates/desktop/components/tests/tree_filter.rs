//! The tree filter and collapse (`visible_entries`) and the pane clamp.

use std::collections::HashSet;

use client_plugin_view::TreeEntry;
use components::tree_filter::{clamp_pane, entry_path, visible_entries};
use gpui::px;

fn entry(label: &str, depth: u16, expandable: bool) -> TreeEntry {
    TreeEntry {
        label: label.into(),
        depth,
        expandable,
        expanded: expandable,
        selected: false,
        checked: None,
        note: None,
    }
}

fn nested() -> Vec<TreeEntry> {
    vec![
        entry("src/", 0, true),
        entry("a.rs", 1, false),
        entry("b/", 1, true),
        entry("c.rs", 2, false),
    ]
}

fn paths(ix: &[usize]) -> HashSet<String> {
    let entries = nested();
    ix.iter().map(|&i| entry_path(&entries, i)).collect()
}

#[test]
fn a_collapsed_folder_stays_collapsed_when_entries_are_added_above_it() {
    let collapsed = paths(&[2]);
    let mut shifted = vec![entry("README.md", 0, false)];
    shifted.extend(nested());
    // "b/" is now index 3; its children stay hidden.
    assert_eq!(visible_entries(&shifted, "", &collapsed), [0, 1, 2, 3]);
    assert_eq!(entry_path(&shifted, 3), entry_path(&nested(), 2));
}

#[test]
fn the_same_label_in_two_folders_is_two_paths() {
    let entries = vec![
        entry("x/", 0, true),
        entry("lib/", 1, true),
        entry("y/", 0, true),
        entry("lib/", 1, true),
    ];
    assert_ne!(entry_path(&entries, 1), entry_path(&entries, 3));
}

#[test]
fn filter_keeps_ancestors() {
    let all = HashSet::new();
    assert_eq!(visible_entries(&nested(), "c.r", &all), [0, 2, 3]);
    assert_eq!(visible_entries(&nested(), "C.RS", &all), [0, 2, 3]);
    assert!(visible_entries(&nested(), "zzz", &all).is_empty());
}

#[test]
fn collapse_hides_descendants() {
    let collapsed = paths(&[0]);
    assert_eq!(visible_entries(&nested(), "", &collapsed), [0]);
    let inner = paths(&[2]);
    assert_eq!(visible_entries(&nested(), "", &inner), [0, 1, 2]);
}

#[test]
fn filter_ignores_collapse() {
    let collapsed = paths(&[0, 2]);
    assert_eq!(visible_entries(&nested(), "c.r", &collapsed), [0, 2, 3]);
}

#[test]
fn empty_filter_restores_collapse() {
    let collapsed = paths(&[2]);
    assert_eq!(visible_entries(&nested(), "c.r", &collapsed), [0, 2, 3]);
    assert_eq!(visible_entries(&nested(), "", &collapsed), [0, 1, 2]);
    assert_eq!(
        visible_entries(&nested(), "", &HashSet::new()),
        [0, 1, 2, 3]
    );
}

#[test]
fn clamp_pane_bounds() {
    assert_eq!(clamp_pane(px(100.0)), px(200.0));
    assert_eq!(clamp_pane(px(900.0)), px(480.0));
    assert_eq!(clamp_pane(px(300.0)), px(300.0));
}
