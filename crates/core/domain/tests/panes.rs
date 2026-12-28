//! `Input::ShowInPanes`: what the panes of a split window show stays loaded
//! while they show it, and nothing is read by moving between them.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{Bootstrap, Effect, HistoryPage, Input, MAX_HELD_WINDOWS, WorkspaceState, reduce};
use settings::WorkspaceKey;

/// C0..Cn, each unread: read up to 1, with 2 and 3 after it.
fn state(n: usize) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    let conversations = (0..n)
        .map(|i| {
            let mut c = conv(&format!("C{i}"), &format!("c{i}"));
            c.unread = true;
            c.last_read = Some(ts("1.000000"));
            c.latest = Some(ts("3.000000"));
            c
        })
        .collect();
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations,
            members: vec![],
        }),
    );
    s
}

fn load(s: &mut WorkspaceState, c: &str) {
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid(c),
            page: HistoryPage {
                messages: ["1.000000", "2.000000", "3.000000"]
                    .iter()
                    .map(|t| msg(c, t, "m"))
                    .collect(),
                has_more: false,
                thread_read: None,
            },
        },
    );
}

fn panes(s: &mut WorkspaceState, entered: Option<&str>, beside: &[&str]) -> Vec<Effect> {
    reduce(
        s,
        Input::ShowInPanes {
            entered: entered.map(cid),
            beside: beside.iter().map(|c| cid(c)).collect(),
        },
    )
}

fn focus(s: &mut WorkspaceState, c: &str, active: bool) {
    reduce(
        s,
        Input::Focus {
            conversation: Some(cid(c)),
            at_bottom: true,
            window_active: active,
        },
    );
}

fn unread(s: &WorkspaceState, c: &str) -> bool {
    s.conversations[&cid(c)].unread
}

fn reads(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::MarkRead { .. }))
}

#[test]
fn a_conversation_beside_is_held_and_not_read() {
    let mut s = state(2);
    load(&mut s, "C0");
    let fx = panes(&mut s, None, &["C0"]);
    assert!(!reads(&fx));
    assert!(unread(&s, "C0"));
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
    // It is not what the user has open.
    assert_eq!(s.opened, None);
}

#[test]
fn entering_a_pane_opens_its_conversation_without_reading_it() {
    let mut s = state(2);
    load(&mut s, "C0");
    panes(&mut s, None, &["C0"]);
    let fx = panes(&mut s, Some("C0"), &[]);
    assert!(!reads(&fx));
    assert!(unread(&s, "C0"));
    assert_eq!(s.opened, Some(cid("C0")));
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
    // Its timeline reports the user at the bottom: that reads it.
    focus(&mut s, "C0", true);
    assert!(!unread(&s, "C0"));
}

#[test]
fn a_window_let_go_is_fetched_when_its_pane_is_entered() {
    let mut s = state(1);
    let fx = panes(&mut s, Some("C0"), &[]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::FetchHistory { conversation, before: None } if *conversation == cid("C0")
    )));
}

#[test]
fn the_divider_stays_while_the_focus_goes_and_comes_back() {
    let mut s = state(2);
    reduce(&mut s, Input::Open(cid("C0")));
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
    panes(&mut s, Some("C1"), &["C0"]);
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
    panes(&mut s, Some("C0"), &["C1"]);
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
}

#[test]
fn a_mark_unread_stays_while_a_pane_shows_it() {
    let mut s = state(3);
    load(&mut s, "C0");
    reduce(&mut s, Input::Open(cid("C0")));
    focus(&mut s, "C0", true);
    reduce(&mut s, Input::MarkUnread(mid("C0", "3.000000")));
    panes(&mut s, Some("C1"), &["C0"]);
    focus(&mut s, "C1", true);
    assert!(unread(&s, "C0"));
    panes(&mut s, Some("C0"), &["C1"]);
    focus(&mut s, "C0", true);
    assert!(unread(&s, "C0"));
    // Its pane is gone: the next visit reads it, as with one pane.
    panes(&mut s, Some("C1"), &[]);
    focus(&mut s, "C1", true);
    focus(&mut s, "C0", true);
    assert!(!unread(&s, "C0"));
}

/// The timelines report on their own time: the pane that was left can say so
/// when the next one is already entered.
#[test]
fn a_late_report_of_the_pane_left_keeps_the_mark_unread() {
    let mut s = state(3);
    load(&mut s, "C0");
    reduce(&mut s, Input::Open(cid("C0")));
    focus(&mut s, "C0", true);
    reduce(&mut s, Input::MarkUnread(mid("C0", "3.000000")));
    panes(&mut s, Some("C1"), &["C0"]);
    focus(&mut s, "C0", false);
    focus(&mut s, "C1", true);
    panes(&mut s, Some("C0"), &["C1"]);
    focus(&mut s, "C1", false);
    focus(&mut s, "C0", true);
    assert!(unread(&s, "C0"));
    // Its pane shows another one: the mark goes as with one pane.
    reduce(&mut s, Input::Open(cid("C2")));
    focus(&mut s, "C2", true);
    focus(&mut s, "C0", true);
    assert!(!unread(&s, "C0"));
}

#[test]
fn marking_unread_beside_moves_the_divider_of_the_pane() {
    let mut s = state(2);
    load(&mut s, "C0");
    panes(&mut s, None, &["C0"]);
    reduce(&mut s, Input::MarkUnread(mid("C0", "3.000000")));
    assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("2.000000"))));
}

#[test]
fn a_pane_holds_only_what_it_shows() {
    let n = MAX_HELD_WINDOWS * 2;
    let mut s = state(n + 1);
    reduce(&mut s, Input::Open(cid("C0")));
    // C0 stays beside: it outlives the recent ones.
    for i in 1..=n {
        panes(&mut s, Some(&format!("C{i}")), &["C0"]);
    }
    assert!(s.windows.contains_key(&cid("C0")));
    assert!(s.windows.len() <= MAX_HELD_WINDOWS + 1);
    // Every one was beside for a while and is not any more.
    for i in 0..=n {
        let next = format!("C{}", (i + 1) % (n + 1));
        panes(&mut s, Some(&next), &[&format!("C{i}")]);
    }
    panes(&mut s, None, &[]);
    reduce(&mut s, Input::Open(cid("C5")));
    assert_eq!(s.windows.len(), MAX_HELD_WINDOWS);
}

#[test]
fn holding_does_not_make_a_conversation_recent() {
    let mut s = state(MAX_HELD_WINDOWS + 1);
    for i in 0..MAX_HELD_WINDOWS {
        reduce(&mut s, Input::Open(cid(&format!("C{i}"))));
    }
    panes(&mut s, None, &["C0"]);
    panes(&mut s, None, &[]);
    // C0 is still the oldest one: it makes room.
    reduce(&mut s, Input::Open(cid(&format!("C{MAX_HELD_WINDOWS}"))));
    assert!(!s.windows.contains_key(&cid("C0")));
    assert!(s.windows.contains_key(&cid("C1")));
}

#[test]
fn a_pane_and_a_pop_out_hold_the_same_conversation_apart() {
    let n = MAX_HELD_WINDOWS + 5;
    for pane_first in [true, false] {
        let mut s = state(n + 1);
        reduce(&mut s, Input::OpenUnfocused(cid("C0")));
        assert_eq!(s.popout_marker(&cid("C0")), Some(Some(ts("1.000000"))));
        panes(&mut s, None, &["C0"]);
        if pane_first {
            panes(&mut s, None, &[]);
            assert_eq!(s.popout_marker(&cid("C0")), Some(Some(ts("1.000000"))));
        } else {
            reduce(&mut s, Input::CloseUnfocused(cid("C0")));
            assert_eq!(s.popout_marker(&cid("C0")), None);
            assert_eq!(s.opened_marker(&cid("C0")), Some(Some(ts("1.000000"))));
        }
        for i in 1..=n {
            reduce(&mut s, Input::Open(cid(&format!("C{i}"))));
        }
        assert!(s.windows.contains_key(&cid("C0")), "{pane_first}");
    }
}

#[test]
fn a_pop_out_still_reads_what_it_opens() {
    let mut s = state(1);
    let fx = reduce(&mut s, Input::OpenUnfocused(cid("C0")));
    assert!(reads(&fx));
    assert!(!unread(&s, "C0"));
}
