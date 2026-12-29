//! The workspace's custom emoji list is what turns `:codes:` into pictures. A
//! failed load of it is logged by kind and asked for again a few times, each
//! wait longer than the one before, and the list already held stays.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeProvider, Op, conv, member, uid};
use domain::{Capabilities, ChatProvider, CustomEmoji, ImageRef, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla::session::WorkspaceSession;
use store::MemoryStore;

use crate::support::settle;

fn emoji(name: &str) -> CustomEmoji {
    CustomEmoji {
        shortcode: name.into(),
        image: ImageRef::Web(format!("https://example.invalid/{name}.gif").into()),
    }
}

fn provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        custom_emoji: true,
        ..Default::default()
    });
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_custom_emoji(emoji("one"));
    Arc::new(p)
}

fn start(cx: &mut TestAppContext, p: &Arc<FakeProvider>) -> Entity<WorkspaceSession> {
    cx.executor().allow_parking();
    let p: Arc<dyn ChatProvider> = p.clone();
    let s = cx.new(|cx| WorkspaceSession::new(p, Arc::new(MemoryStore::default()), cx));
    settle(cx);
    s
}

fn held(cx: &mut TestAppContext, s: &Entity<WorkspaceSession>) -> Vec<String> {
    s.read_with(cx, |s, _| {
        let mut names: Vec<_> = s
            .state()
            .custom_emoji
            .keys()
            .map(ToString::to_string)
            .collect();
        names.sort();
        names
    })
}

fn wait(cx: &mut TestAppContext, secs: u64) {
    for _ in 0..secs {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
    }
    settle(cx);
}

/// This test's log; the returned folder must outlive it.
fn log() -> (tempfile::TempDir, impl Fn() -> Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    parla::log::init(dir.path());
    let at = dir.path().to_path_buf();
    (dir, move || {
        parla::log::tail(&at, 1000)
            .into_iter()
            .filter(|l| l.contains("custom emoji load failed"))
            .collect()
    })
}

#[gpui::test]
fn a_list_that_failed_to_load_is_asked_for_again(cx: &mut TestAppContext) {
    let p = provider();
    p.fail_next(Op::CustomEmoji, ProviderError::RateLimited);
    p.fail_next(Op::CustomEmoji, ProviderError::Network("down".into()));
    let s = start(cx, &p);
    assert!(held(cx, &s).is_empty(), "the first load failed");
    wait(cx, 60);
    assert_eq!(held(cx, &s), ["one"]);
}

#[gpui::test]
fn a_failed_refresh_keeps_the_list_and_logs_only_the_kind(cx: &mut TestAppContext) {
    let (_dir, lines) = log();
    let p = provider();
    let s = start(cx, &p);
    assert_eq!(held(cx, &s), ["one"]);
    p.add_custom_emoji(emoji("two"));
    p.fail_next(
        Op::CustomEmoji,
        ProviderError::Network("private detail".into()),
    );
    p.push_event(ProviderEvent::CustomEmojiChanged);
    settle(cx);
    assert_eq!(held(cx, &s), ["one"], "the list held stays");
    let logged = lines();
    assert_eq!(logged.len(), 1, "one line for one failure: {logged:?}");
    assert!(logged[0].ends_with("custom emoji load failed: network"));
    wait(cx, 60);
    assert_eq!(held(cx, &s), ["one", "two"]);
}

#[gpui::test]
fn a_list_that_keeps_failing_is_not_polled(cx: &mut TestAppContext) {
    let (_dir, lines) = log();
    let p = provider();
    for _ in 0..500 {
        p.fail_next(Op::CustomEmoji, ProviderError::RateLimited);
    }
    let _s = start(cx, &p);
    wait(cx, 1800);
    let tried = lines().len();
    assert!(
        (3..=8).contains(&tried),
        "asked {tried} times in 30 minutes"
    );
    wait(cx, 1800);
    assert_eq!(lines().len(), tried, "it gave up until the next change");
}

#[gpui::test]
fn a_refused_list_is_not_asked_for_again(cx: &mut TestAppContext) {
    let (_dir, lines) = log();
    let p = provider();
    p.fail_next(
        Op::CustomEmoji,
        ProviderError::NotAllowed("private detail".into()),
    );
    let s = start(cx, &p);
    wait(cx, 1800);
    assert_eq!(lines().len(), 1);
    assert!(held(cx, &s).is_empty());
}
