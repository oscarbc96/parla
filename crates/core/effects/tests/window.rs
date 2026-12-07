//! `FetchAround` and `FetchNewer`: the store first, then the provider.

use domain::test_support::{Op, cid, mid, msg, ts};
use domain::{Effect, Input, Message, PersistOp, ProviderError};
use effects::Settled;
use store::Store;

use crate::support::{Rig, rig, texts};

fn many(n: u32) -> Vec<Message> {
    (1..=n)
        .map(|i| msg("c1", &format!("{i}.0"), &format!("m{i}")))
        .collect()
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
fn newer_provider_error() {
    let r = rig(3);
    let err = ProviderError::Network("down".into());
    r.fake.fail_next(Op::HistoryBetween, err.clone());
    let Settled::Failed { effect, error } = newer(&r, "2.0") else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchNewer { .. }));
    assert_eq!(error, Some(err));
}

#[test]
fn newer_out_of_reach_is_a_failure_without_an_error() {
    // Pages of one message, far more messages than the pages tried: no page
    // touches `after`, so the provider has nothing that serves.
    let r = rig(1);
    r.fake.add_messages(&cid("c1"), many(30));
    let Settled::Failed { effect, error } = newer(&r, "0.5") else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchNewer { .. }));
    assert_eq!(error, None);
}
