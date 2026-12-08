//! `FetchAround` and `FetchNewer`: the store first, then the provider.

use domain::test_support::{Op, cid, mid, msg, ts};
use domain::{Effect, Gap, Input, Message, PersistOp, ProviderError};
use effects::Settled;
use store::Store;

use crate::support::{Rig, rig, texts};

fn many(n: u32) -> Vec<Message> {
    (1..=n)
        .map(|i| msg("c1", &format!("{i}.0"), &format!("m{i}")))
        .collect()
}

fn some(ns: &[u32]) -> Vec<Message> {
    ns.iter()
        .map(|i| msg("c1", &format!("{i}.0"), &format!("m{i}")))
        .collect()
}

fn hole(r: &Rig, after: &str, before: &str) {
    futures::executor::block_on(r.store.apply(
        &r.runner.workspace,
        PersistOp::AddGap(Gap {
            conversation: cid("c1"),
            after: ts(after),
            before: ts(before),
        }),
    ))
    .expect("gap stored");
}

fn store_all(r: &Rig, ms: Vec<Message>) {
    futures::executor::block_on(r.store.apply(
        &r.runner.workspace,
        PersistOp::Messages {
            conversation: cid("c1"),
            messages: ms,
        },
    ))
    .expect("stored");
}

fn around(r: &Rig, t: &str) -> Settled {
    r.run(Effect::FetchAround {
        target: mid("c1", t),
    })
}

fn newer(r: &Rig, after: &str) -> Settled {
    r.run(Effect::FetchNewer {
        conversation: cid("c1"),
        after: ts(after),
    })
}

#[test]
fn around_from_the_provider_when_the_store_is_empty() {
    let r = rig(4);
    r.fake.add_messages(&cid("c1"), many(10));
    let Settled::Input(Input::AroundLoaded { target, page }) = around(&r, "5.0") else {
        panic!("not loaded");
    };
    assert_eq!(target, mid("c1", "5.0"));
    assert!(texts(&page.messages).contains(&"m5"));
    assert!(r.fake.request_count() > 0);
}

#[test]
fn around_from_the_store_asks_no_one() {
    let r = rig(4);
    store_all(&r, many(10));
    let Settled::Input(Input::AroundLoaded { page, .. }) = around(&r, "5.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m3", "m4", "m5", "m6", "m7"]);
    assert!(page.has_more_before && page.has_more_after);
    assert_eq!(r.fake.request_count(), 0);
}

#[test]
fn around_a_partial_store_page_serves_when_the_provider_is_down() {
    let r = rig(4);
    store_all(&r, many(3));
    r.fake
        .fail_next(Op::History, ProviderError::Network("down".into()));
    let Settled::Input(Input::AroundLoaded { page, .. }) = around(&r, "2.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m1", "m2", "m3"]);
}

#[test]
fn around_with_nothing_held_and_the_provider_down_fails() {
    let r = rig(4);
    let err = ProviderError::Network("down".into());
    r.fake.fail_next(Op::History, err.clone());
    let Settled::Failed { effect, error } = around(&r, "5.0") else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchAround { .. }));
    assert_eq!(error, Some(err));
}

#[test]
fn newer_from_a_full_store_page_asks_no_one() {
    let r = rig(3);
    store_all(&r, many(10));
    let Settled::Input(Input::NewerLoaded {
        conversation,
        after,
        page,
    }) = newer(&r, "2.0")
    else {
        panic!("not loaded");
    };
    assert_eq!((conversation, after), (cid("c1"), ts("2.0")));
    assert_eq!(texts(&page.messages), ["m3", "m4", "m5"]);
    assert!(page.has_more);
    assert_eq!(r.fake.request_count(), 0);
}

#[test]
fn newer_from_the_provider_when_the_store_is_empty() {
    let r = rig(3);
    r.fake.add_messages(&cid("c1"), many(5));
    let Settled::Input(Input::NewerLoaded { page, .. }) = newer(&r, "2.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m3", "m4", "m5"]);
    assert!(!page.has_more);
}

#[test]
fn newer_provider_error_feeds_newer_failed_with_the_error() {
    let r = rig(3);
    let err = ProviderError::Network("down".into());
    r.fake.fail_next(Op::HistoryBetween, err.clone());
    let Settled::InputFailed { input, error } = newer(&r, "2.0") else {
        panic!("not failed");
    };
    let Input::NewerFailed {
        conversation,
        after,
    } = input
    else {
        panic!("not NewerFailed");
    };
    assert_eq!((conversation, after), (cid("c1"), ts("2.0")));
    assert_eq!(error, Some(err));
}

#[test]
fn newer_out_of_reach_feeds_newer_failed_without_an_error() {
    // Pages of one message, far more messages than the pages tried: no page
    // touches `after`, so the provider has nothing that serves. The reducer
    // still hears `NewerFailed` (it clears its in-flight mark); the missing
    // error tells the host to jump to the latest messages.
    let r = rig(1);
    r.fake.add_messages(&cid("c1"), many(30));
    let Settled::InputFailed { input, error } = newer(&r, "0.5") else {
        panic!("not failed");
    };
    assert!(matches!(input, Input::NewerFailed { .. }));
    assert_eq!(error, None);
}

#[test]
fn around_stops_at_a_hole() {
    // m5..m7 are missing between the stored 4.0 and 8.0: the page after 3.0
    // ends at 4.0 and says more follows, the provider being down.
    let r = rig(4);
    store_all(&r, some(&[1, 2, 3, 4, 8, 9, 10]));
    hole(&r, "4.0", "8.0");
    r.fake
        .fail_next(Op::History, ProviderError::Network("down".into()));
    let Settled::Input(Input::AroundLoaded { page, .. }) = around(&r, "3.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m1", "m2", "m3", "m4"]);
    assert!(page.has_more_after);
}

#[test]
fn around_stops_at_a_hole_before_the_target() {
    let r = rig(4);
    store_all(&r, some(&[1, 2, 6, 7, 8, 9]));
    hole(&r, "2.0", "6.0");
    r.fake
        .fail_next(Op::History, ProviderError::Network("down".into()));
    let Settled::Input(Input::AroundLoaded { page, .. }) = around(&r, "7.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m6", "m7", "m8", "m9"]);
    assert!(page.has_more_before);
}

#[test]
fn around_keeps_the_held_page_when_the_provider_page_lacks_the_target() {
    let r = rig(4);
    store_all(&r, many(3));
    // The provider knows other messages only: its page does not hold 2.0.
    r.fake.add_messages(&cid("c1"), some(&[20, 21, 22, 23, 24]));
    let Settled::Input(Input::AroundLoaded { page, .. }) = around(&r, "2.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m1", "m2", "m3"]);
}

#[test]
fn newer_inside_a_hole_asks_only_up_to_its_end() {
    // Nothing stored above the hole: the provider answers the hole's own
    // messages (5..7), not the newest ones.
    let r = rig(5);
    store_all(&r, some(&[1, 2, 3, 4]));
    hole(&r, "4.0", "8.0");
    r.fake.add_messages(&cid("c1"), many(10));
    let Settled::Input(Input::NewerLoaded { page, .. }) = newer(&r, "4.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m5", "m6", "m7"]);
    assert!(page.has_more);
}

#[test]
fn newer_with_the_hole_used_up_continues_with_the_stored_rows() {
    let r = rig(5);
    store_all(&r, some(&[1, 2, 3, 4, 8, 9, 10]));
    hole(&r, "4.0", "8.0");
    r.fake.add_messages(&cid("c1"), many(10));
    let Settled::Input(Input::NewerLoaded { page, .. }) = newer(&r, "4.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m5", "m6", "m7", "m8", "m9"]);
    assert!(page.has_more);
}

#[test]
fn newer_with_an_empty_hole_asks_the_provider_again_without_a_bound() {
    // The provider has nothing between 4.0 and 8.0 and nothing is stored over
    // the hole: the second ask has no upper bound and finds 5.0 onwards.
    let r = rig(5);
    store_all(&r, some(&[1, 2, 3, 4]));
    hole(&r, "4.0", "8.0");
    r.fake.add_messages(&cid("c1"), some(&[1, 2, 3, 4, 9, 10]));
    let Settled::Input(Input::NewerLoaded { page, .. }) = newer(&r, "4.0") else {
        panic!("not loaded");
    };
    assert_eq!(texts(&page.messages), ["m9", "m10"]);
    assert!(
        r.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, domain::test_support::Call::HistoryBetween { .. }))
            .count()
            >= 2
    );
}

fn detached_state() -> domain::WorkspaceState {
    window_state(true)
}

fn window_state(has_more_after: bool) -> domain::WorkspaceState {
    use domain::{AroundPage, WorkspaceState, reduce};
    let mut st = WorkspaceState::new(settings::WorkspaceKey::new("fake", "w1"), 200);
    let _ = reduce(
        &mut st,
        Input::AroundLoaded {
            target: mid("c1", "2.0"),
            page: AroundPage {
                messages: some(&[1, 2, 3]),
                has_more_before: false,
                has_more_after,
            },
        },
    );
    st
}

#[test]
fn a_window_stuck_behind_the_live_end_is_known() {
    let st = detached_state();
    assert!(effects::newer_stuck(&st, &cid("c1"), &ts("3.0")));
}

#[test]
fn a_live_window_ending_at_the_page_is_not_stuck() {
    let st = window_state(false);
    assert!(st.windows[&cid("c1")].is_live());
    assert!(!effects::newer_stuck(&st, &cid("c1"), &ts("3.0")));
}

#[test]
fn a_window_that_moved_on_is_not_stuck() {
    let st = detached_state();
    // The fetch asked after another message than the window now ends at.
    assert!(!effects::newer_stuck(&st, &cid("c1"), &ts("2.0")));
    assert!(!effects::newer_stuck(&st, &cid("c2"), &ts("3.0")));
}

fn older(r: &Rig, oldest: &str, page: usize) -> effects::Older {
    futures::executor::block_on(effects::older(
        &*r.store,
        &r.runner.workspace,
        &cid("c1"),
        &ts(oldest),
        page,
    ))
}

#[test]
fn older_from_the_store_oldest_first() {
    let r = rig(4);
    store_all(&r, many(10));
    let effects::Older::Store(v) = older(&r, "8.0", 3) else {
        panic!("the store has it");
    };
    assert_eq!(texts(&v), ["m5", "m6", "m7"]);
}

#[test]
fn older_with_nothing_stored_asks_the_provider_for_everything_before() {
    let r = rig(4);
    store_all(&r, some(&[8, 9]));
    let effects::Older::Remote { after, before } = older(&r, "8.0", 3) else {
        panic!("the provider is asked");
    };
    assert_eq!((after, before), (None, ts("8.0")));
}

#[test]
fn older_crosses_a_recorded_hole_through_the_provider() {
    let r = rig(4);
    store_all(&r, some(&[1, 2, 8, 9]));
    hole(&r, "2.0", "8.0");
    let effects::Older::Remote { after, before } = older(&r, "8.0", 3) else {
        panic!("the hole is the provider's");
    };
    assert_eq!((after, before), (Some(ts("2.0")), ts("8.0")));
}

#[test]
fn older_stops_a_store_page_at_a_recorded_hole() {
    let r = rig(10);
    store_all(&r, some(&[1, 2, 8, 9, 10, 11]));
    hole(&r, "2.0", "8.0");
    let effects::Older::Store(page) = older(&r, "11.0", 10) else {
        panic!("rows above the hole are the store's");
    };
    let got: Vec<_> = page.iter().map(|m| m.id.ts.clone()).collect();
    assert_eq!(got, vec![ts("8.0"), ts("9.0"), ts("10.0")]);
}
