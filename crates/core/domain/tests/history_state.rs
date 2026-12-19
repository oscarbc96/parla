//! Load-more and first-page bookkeeping: the guards, the flag transitions and
//! that nothing is asked twice.

use std::sync::Arc;

use domain::test_support::{cid, conv, msg, ts, uid};
use domain::{
    Bootstrap, ConversationId, Effect, HistoryPage, Input, MessageTs, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "general"), conv("C2", "random")],
            members: vec![],
        }),
    );
    s
}

fn page(c: &str, tss: &[&str], has_more: bool) -> HistoryPage {
    HistoryPage {
        messages: tss.iter().map(|t| msg(c, t, "m")).collect(),
        has_more,
        thread_read: None,
    }
}

/// A window of `C1` holding `2.000000`, with history before it when `more`.
fn loaded(more: bool) -> WorkspaceState {
    let mut s = state();
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: page("C1", &["2.000000"], more),
        },
    );
    s
}

fn load_older(s: &mut WorkspaceState, c: &str) -> Vec<Effect> {
    reduce(
        s,
        Input::LoadOlder {
            conversation: cid(c),
        },
    )
}

fn fetch_older(fx: &[Effect]) -> Vec<(ConversationId, MessageTs)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::FetchOlder {
                conversation,
                before,
            } => Some((conversation.clone(), before.clone())),
            _ => None,
        })
        .collect()
}

fn first_page_fetches(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::FetchHistory { before: None, .. }))
        .count()
}

#[test]
fn load_older_without_a_window_does_nothing() {
    let mut s = state();
    assert!(fetch_older(&load_older(&mut s, "C1")).is_empty());
    assert!(!s.is_loading_older(&cid("C1")));
}

#[test]
fn load_older_without_more_history_does_nothing() {
    let mut s = loaded(false);
    assert!(fetch_older(&load_older(&mut s, "C1")).is_empty());
    assert!(!s.is_loading_older(&cid("C1")));
}

#[test]
fn load_older_asks_below_the_oldest_row_and_marks_loading() {
    let mut s = loaded(true);
    let fx = load_older(&mut s, "C1");
    assert_eq!(fetch_older(&fx), vec![(cid("C1"), ts("2.000000"))]);
    assert!(s.is_loading_older(&cid("C1")));
}

#[test]
fn load_older_does_not_ask_twice() {
    let mut s = loaded(true);
    assert_eq!(fetch_older(&load_older(&mut s, "C1")).len(), 1);
    assert!(fetch_older(&load_older(&mut s, "C1")).is_empty());
}

#[test]
fn loading_is_per_conversation() {
    let mut s = loaded(true);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("C2"),
            page: page("C2", &["3.000000"], true),
        },
    );
    assert_eq!(fetch_older(&load_older(&mut s, "C1")).len(), 1);
    assert_eq!(fetch_older(&load_older(&mut s, "C2")).len(), 1);
}

#[test]
fn an_older_page_clears_loading() {
    let mut s = loaded(true);
    load_older(&mut s, "C1");
    reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("C1"),
            before: ts("2.000000"),
            page: page("C1", &["1.000000"], true),
        },
    );
    assert!(!s.is_loading_older(&cid("C1")));
    // The anchor moved: load more asks below the new oldest row.
    let fx = load_older(&mut s, "C1");
    assert_eq!(fetch_older(&fx), vec![(cid("C1"), ts("1.000000"))]);
}

#[test]
fn an_older_page_that_does_not_join_clears_loading_too() {
    let mut s = loaded(true);
    load_older(&mut s, "C1");
    reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("C1"),
            before: ts("9.000000"),
            page: page("C1", &["1.000000"], true),
        },
    );
    assert!(!s.is_loading_older(&cid("C1")));
}

#[test]
fn a_lost_older_page_clears_loading() {
    let mut s = loaded(true);
    load_older(&mut s, "C1");
    reduce(
        &mut s,
        Input::OlderFailed {
            conversation: cid("C1"),
        },
    );
    assert!(!s.is_loading_older(&cid("C1")));
    assert_eq!(fetch_older(&load_older(&mut s, "C1")).len(), 1);
}

#[test]
fn a_failed_first_page_is_marked_and_not_pending() {
    let mut s = state();
    assert!(s.begin_history(&cid("C1")));
    assert!(s.is_history_pending(&cid("C1")));
    reduce(&mut s, Input::HistoryFailed(cid("C1")));
    assert!(s.history_failed(&cid("C1")));
    assert!(!s.is_history_pending(&cid("C1")));
    assert!(!s.history_failed(&cid("C2")));
}

#[test]
fn retry_asks_the_first_page_only_when_failed() {
    let mut s = state();
    let retry = |s: &mut WorkspaceState| {
        reduce(
            s,
            Input::RetryHistory {
                conversation: cid("C1"),
            },
        )
    };
    assert_eq!(first_page_fetches(&retry(&mut s)), 0);
    reduce(&mut s, Input::HistoryFailed(cid("C1")));
    assert_eq!(first_page_fetches(&retry(&mut s)), 1);
    assert!(!s.history_failed(&cid("C1")));
    // Failed no more: a second retry asks nothing.
    assert_eq!(first_page_fetches(&retry(&mut s)), 0);
}

#[test]
fn retry_does_not_ask_while_the_first_page_is_pending() {
    let mut s = state();
    reduce(&mut s, Input::HistoryFailed(cid("C1")));
    assert!(s.begin_history(&cid("C1")));
    let fx = reduce(
        &mut s,
        Input::RetryHistory {
            conversation: cid("C1"),
        },
    );
    assert_eq!(first_page_fetches(&fx), 0);
}

#[test]
fn begin_history_asks_once_and_clears_failed() {
    let mut s = state();
    reduce(&mut s, Input::HistoryFailed(cid("C1")));
    assert!(s.begin_history(&cid("C1")));
    assert!(!s.history_failed(&cid("C1")));
    assert!(!s.begin_history(&cid("C1")));
}

#[test]
fn the_first_page_landing_clears_pending_and_failed() {
    let mut s = state();
    assert!(s.begin_history(&cid("C1")));
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: page("C1", &["2.000000"], false),
        },
    );
    assert!(!s.is_history_pending(&cid("C1")));
    assert!(!s.history_failed(&cid("C1")));
    assert!(s.begin_history(&cid("C1")));
}

#[test]
fn a_newest_page_under_a_bottom_focus_is_read() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Focus {
            conversation: Some(cid("C1")),
            at_bottom: true,
            window_active: true,
        },
    );
    let fx = reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: page("C1", &["2.000000"], false),
        },
    );
    assert!(fx.iter().any(
        |e| matches!(e, Effect::MarkRead { conversation, ts: t } if *conversation == cid("C1") && *t == ts("2.000000"))
    ));
}

#[test]
fn a_newest_page_of_an_inactive_window_is_not_read() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Focus {
            conversation: Some(cid("C1")),
            at_bottom: true,
            window_active: false,
        },
    );
    let fx = reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: page("C1", &["2.000000"], false),
        },
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::MarkRead { .. })));
}

#[test]
fn begin_effect_marks_history_fetches_and_refuses_a_second_first_page() {
    let mut s = state();
    let first = Effect::FetchHistory {
        conversation: cid("C1"),
        before: None,
    };
    assert!(s.begin_effect(&first));
    assert!(s.is_history_pending(&cid("C1")));
    assert!(!s.begin_effect(&first));
    let older = Effect::FetchHistory {
        conversation: cid("C1"),
        before: Some(ts("1.000000")),
    };
    assert!(s.begin_effect(&older));
    assert!(s.is_loading_older(&cid("C1")));
    assert!(matches!(
        WorkspaceState::older_failed_input(&older),
        Some(Input::OlderFailed { conversation }) if conversation == cid("C1")
    ));
    assert!(WorkspaceState::older_failed_input(&first).is_none());
}
