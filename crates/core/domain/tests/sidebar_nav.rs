//! Unread and neighbour navigation over sidebar rows in the order shown.

use std::collections::BTreeSet;
use std::sync::Arc;

use domain::ConversationId;
use domain::WorkspaceState;
use domain::sidebar::{
    MemberIndex, NavRow, SidebarQuery, adjacent_conversation, nav_rows, next_unread, prev_unread,
    sections,
};
use domain::test_support::conv;
use settings::{SidebarSettings, WorkspaceKey};

fn id(x: &str) -> ConversationId {
    ConversationId(Arc::from(x))
}

/// Rows from `(id, unread, muted)`.
fn rows(list: &[(&'static str, bool, bool)]) -> Vec<(ConversationId, bool, bool)> {
    list.iter().map(|(i, u, m)| (id(i), *u, *m)).collect()
}

fn nav(list: &[(ConversationId, bool, bool)]) -> Vec<NavRow<'_>> {
    list.iter()
        .map(|(id, unread, muted)| NavRow {
            id,
            unread: *unread,
            muted: *muted,
        })
        .collect()
}

#[test]
fn next_and_prev_unread_wrap_and_skip_muted() {
    let l = rows(&[
        ("C1", true, false),
        ("C2", true, true),
        ("C3", false, false),
        ("C4", true, false),
    ]);
    let r = nav(&l);
    assert_eq!(next_unread(&r, Some(&id("C1"))), Some(id("C4")));
    assert_eq!(next_unread(&r, Some(&id("C4"))), Some(id("C1")));
    assert_eq!(prev_unread(&r, Some(&id("C1"))), Some(id("C4")));
    assert_eq!(next_unread(&r, None), Some(id("C1")));
    assert_eq!(prev_unread(&r, None), Some(id("C4")));
}

#[test]
fn a_read_selection_takes_the_unread_below_or_above_it() {
    let l = rows(&[
        ("C1", true, false),
        ("C2", false, false),
        ("C3", true, false),
    ]);
    let r = nav(&l);
    assert_eq!(next_unread(&r, Some(&id("C2"))), Some(id("C3")));
    assert_eq!(prev_unread(&r, Some(&id("C2"))), Some(id("C1")));
}

#[test]
fn unread_is_none_when_nothing_or_only_the_selection_is() {
    let only = rows(&[("C1", true, false), ("C1", true, false)]);
    assert_eq!(next_unread(&nav(&only), Some(&id("C1"))), None);
    assert_eq!(prev_unread(&nav(&only), Some(&id("C1"))), None);
    let none = rows(&[("C1", false, false)]);
    assert_eq!(next_unread(&nav(&none), None), None);
    assert_eq!(prev_unread(&nav(&none), None), None);
}

#[test]
fn adjacent_steps_over_every_row_once_and_wraps() {
    // C1 sits in two sections: it counts once, where it comes first.
    let l = rows(&[
        ("C1", true, false),
        ("C2", false, true),
        ("C1", true, false),
        ("C3", false, false),
    ]);
    let r = nav(&l);
    assert_eq!(
        adjacent_conversation(&r, Some(&id("C1")), true),
        Some(id("C2"))
    );
    assert_eq!(
        adjacent_conversation(&r, Some(&id("C3")), true),
        Some(id("C1"))
    );
    assert_eq!(
        adjacent_conversation(&r, Some(&id("C1")), false),
        Some(id("C3"))
    );
    assert_eq!(adjacent_conversation(&r, None, true), Some(id("C1")));
    assert_eq!(adjacent_conversation(&r, None, false), Some(id("C3")));
    let one = rows(&[("C1", false, false)]);
    assert_eq!(
        adjacent_conversation(&nav(&one), Some(&id("C1")), true),
        None
    );
    assert_eq!(adjacent_conversation(&[], None, true), None);
}

#[test]
fn nav_rows_follow_the_sections_in_order() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "acme"), 50);
    for (i, unread) in [("C1", false), ("C2", true)] {
        let mut c = conv(i, i);
        c.unread = unread;
        s.conversations.insert(c.id.clone(), c);
    }
    let secs = sections(
        &s,
        &MemberIndex::build(&s),
        &SidebarQuery {
            selected: None,
            pinned: None,
            dms_expanded: false,
            collapsed: &BTreeSet::new(),
            settings: &SidebarSettings::default(),
            unknown_name: "Unknown",
        },
    );
    let got: Vec<(&str, bool)> = nav_rows(&secs)
        .iter()
        .map(|r| (&*r.id.0, r.unread))
        .collect();
    // "Unreads" first, then "Channels".
    assert_eq!(got, [("C2", true), ("C1", false), ("C2", true)]);
}
