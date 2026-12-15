//! Collapsed previews: Parla's own per-conversation flag, persisted, no provider call.

use domain::test_support::cid;
use domain::{Changed, Effect, Input, PersistOp, WorkspaceState, reduce};
use settings::WorkspaceKey;
use std::collections::HashSet;

fn state() -> WorkspaceState {
    WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100)
}

fn set(c: &str, collapsed: bool) -> Input {
    Input::SetPreviewsCollapsed {
        conversation: cid(c),
        collapsed,
    }
}

#[test]
fn toggle_applies_persists_and_repaints_the_timeline() {
    let mut st = state();
    let fx = reduce(&mut st, set("c1", true));
    assert!(st.previews_collapsed.contains(&cid("c1")));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Changed(Changed::PreviewsCollapsed(c)) if *c == cid("c1")
    )));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::LocalPreviewsCollapsedPut {
            collapsed: true,
            ..
        })
    )));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Call(_))));
    // The same write again changes nothing.
    assert!(reduce(&mut st, set("c1", true)).is_empty());
    let fx = reduce(&mut st, set("c1", false));
    assert!(st.previews_collapsed.is_empty());
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::LocalPreviewsCollapsedPut {
            collapsed: false,
            ..
        })
    )));
}

#[test]
fn first_expand_is_stored_even_when_nothing_changes_in_memory() {
    let mut st = state();
    let fx = reduce(&mut st, set("c1", false));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::LocalPreviewsCollapsedPut {
            collapsed: false,
            ..
        })
    )));
}

#[test]
fn loaded_set_does_not_overwrite_this_sessions_changes() {
    let mut st = state();
    reduce(&mut st, set("c1", false));
    reduce(&mut st, set("c2", true));
    let stored: HashSet<_> = [cid("c1"), cid("c3")].into_iter().collect();
    let fx = reduce(&mut st, Input::PreviewsCollapsedLoaded(stored));
    assert!(!st.previews_collapsed.contains(&cid("c1")));
    assert!(st.previews_collapsed.contains(&cid("c2")));
    assert!(st.previews_collapsed.contains(&cid("c3")));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Changed(Changed::PreviewsCollapsed(c)) if *c == cid("c3")
    )));
}
