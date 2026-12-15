//! The activity feed: open, mark read, live changes and the kept bound.

use std::sync::Arc;

use domain::test_support::{FakeProvider, Op, cid, conv, mid, ts, uid};
use domain::{
    ACTIVITY_KEEP, ActivityItem, ActivityKind, Bootstrap, CallOutput, Capabilities, Changed,
    ChatProvider, Effect, Input, Load, Loaded, Page, ProviderCall, ProviderError, ProviderEvent,
    WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state(activity: bool) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.caps.activity = activity;
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("c1", "general")],
            members: vec![],
        }),
    );
    s
}

fn item(key: &str, at: &str, unread: bool) -> ActivityItem {
    ActivityItem {
        key: Arc::from(key),
        kind: ActivityKind::Mention,
        at: ts(at),
        unread,
        conversation: cid("c1"),
        message: Some(mid("c1", at)),
        thread: None,
        actor: Some(uid("ana")),
        reaction: None,
        count: 0,
    }
}

fn loads(fx: &[Effect]) -> Vec<Load> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Load(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn calls(fx: &[Effect]) -> Vec<ProviderCall> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Call(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

fn has(fx: &[Effect], c: Changed) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Changed(x) if *x == c))
}

fn loaded(s: &mut WorkspaceState, items: Vec<ActivityItem>) -> Vec<Effect> {
    reduce(
        s,
        Input::Loaded(Ok(Loaded::Activity(Page { items, next: None }))),
    )
}

fn keys(s: &WorkspaceState) -> Vec<String> {
    s.activity
        .as_ref()
        .expect("loaded")
        .iter()
        .map(|i| i.key.to_string())
        .collect()
}

#[test]
fn open_loads_and_emits_changed() {
    let mut s = state(true);
    let fx = reduce(&mut s, Input::OpenActivity);
    assert!(matches!(loads(&fx)[..], [Load::Activity { cursor: None }]));
    assert!(s.activity.is_none());
    let fx = loaded(&mut s, vec![item("a", "1.1", true), item("b", "2.2", true)]);
    assert!(has(&fx, Changed::Activity));
    assert_eq!(keys(&s), ["b", "a"]);
}

#[test]
fn open_without_caps_does_nothing() {
    let mut s = state(false);
    let fx = reduce(&mut s, Input::OpenActivity);
    assert!(loads(&fx).is_empty());
    assert!(s.activity.is_none());
}

#[test]
fn open_twice_keeps_one_load_in_flight_then_refreshes() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    let fx = reduce(&mut s, Input::OpenActivity);
    assert!(loads(&fx).is_empty());
    let fx = loaded(&mut s, vec![item("a", "1.1", true)]);
    assert_eq!(loads(&fx).len(), 1);
    // Idle again: a later open reads again.
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let fx = reduce(&mut s, Input::OpenActivity);
    assert_eq!(loads(&fx).len(), 1);
}

#[test]
fn mark_read_flips_unread_and_issues_the_call() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let fx = reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("a"),
        },
    );
    assert!(!s.activity.as_ref().unwrap()[0].unread);
    assert!(has(&fx, Changed::Activity));
    let c = calls(&fx);
    assert!(matches!(&c[..], [ProviderCall::MarkActivityRead(i)] if &*i.key == "a"));
}

#[test]
fn mark_read_failure_reverts() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let fx = reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("a"),
        },
    );
    let call = calls(&fx).remove(0);
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call,
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert!(s.activity.as_ref().unwrap()[0].unread);
    assert!(has(&fx, Changed::Activity));
}

#[test]
fn mark_read_success_stays_read() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let fx = reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("a"),
        },
    );
    let call = calls(&fx).remove(0);
    reduce(
        &mut s,
        Input::CallFinished {
            call,
            result: Ok(CallOutput::None),
        },
    );
    assert!(!s.activity.as_ref().unwrap()[0].unread);
}

#[test]
fn mark_read_on_a_read_or_unknown_item_is_a_no_op() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", false)]);
    let fx = reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("a"),
        },
    );
    assert!(fx.is_empty());
    let fx = reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("zzz"),
        },
    );
    assert!(fx.is_empty());
}

#[test]
fn a_page_in_flight_does_not_unread_an_item_being_marked() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    reduce(&mut s, Input::OpenActivity);
    reduce(
        &mut s,
        Input::MarkActivityRead {
            key: Arc::from("a"),
        },
    );
    loaded(&mut s, vec![item("a", "1.1", true)]);
    assert!(!s.activity.as_ref().unwrap()[0].unread);
}

fn mark(s: &mut WorkspaceState, key: &str) -> ProviderCall {
    let fx = reduce(
        s,
        Input::MarkActivityRead {
            key: Arc::from(key),
        },
    );
    calls(&fx).remove(0)
}

fn finish(s: &mut WorkspaceState, call: ProviderCall, ok: bool) {
    let result = if ok {
        Ok(CallOutput::None)
    } else {
        Err(ProviderError::Network("x".into()))
    };
    reduce(s, Input::CallFinished { call, result });
}

#[test]
fn a_mark_finishing_during_a_page_read_is_followed_by_another_read() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    reduce(&mut s, Input::OpenActivity);
    let call = mark(&mut s, "a");
    finish(&mut s, call, true);
    // The page in flight may predate the mark: a read started after it follows.
    let fx = loaded(&mut s, vec![item("a", "1.1", true)]);
    assert_eq!(loads(&fx).len(), 1);
}

#[test]
fn a_change_during_a_page_read_is_followed_by_another_read() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    reduce(&mut s, Input::OpenActivity);
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("n", "9.9", true))),
    );
    let fx = loaded(&mut s, vec![item("a", "1.1", true)]);
    assert_eq!(loads(&fx).len(), 1);
}

#[test]
fn an_unread_change_for_an_item_being_marked_keeps_it_read() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let _call = mark(&mut s, "a");
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("a", "1.1", true))),
    );
    assert!(!s.activity.as_ref().unwrap()[0].unread);
}

#[test]
fn a_failed_mark_after_a_read_echo_does_not_unread_the_item() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true)]);
    let call = mark(&mut s, "a");
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("a", "1.1", false))),
    );
    finish(&mut s, call, false);
    assert!(!s.activity.as_ref().unwrap()[0].unread);
}

#[test]
fn removed_event_drops_the_held_item() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true), item("b", "2.2", true)]);
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityRemoved {
            key: Arc::from("b"),
        }),
    );
    assert!(has(&fx, Changed::Activity));
    assert_eq!(keys(&s), ["a"]);
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityRemoved {
            key: Arc::from("zzz"),
        }),
    );
    assert!(!has(&fx, Changed::Activity));
}

#[test]
fn changed_event_upserts_by_key_in_order() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    loaded(&mut s, vec![item("a", "1.1", true), item("b", "3.3", true)]);
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("c", "2.2", true))),
    );
    assert!(has(&fx, Changed::Activity));
    assert_eq!(keys(&s), ["b", "c", "a"]);
    // Same key replaces and moves.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("a", "4.4", false))),
    );
    assert_eq!(keys(&s), ["a", "b", "c"]);
    assert!(!s.activity.as_ref().unwrap()[0].unread);
}

#[test]
fn changed_event_keeps_the_bound() {
    let mut s = state(true);
    reduce(&mut s, Input::OpenActivity);
    let all = (1..=ACTIVITY_KEEP + 10)
        .map(|n| item(&format!("k{n}"), &format!("{n}.1"), true))
        .collect();
    loaded(&mut s, all);
    assert_eq!(s.activity.as_ref().unwrap().len(), ACTIVITY_KEEP);
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("new", "999.1", true))),
    );
    let k = keys(&s);
    assert_eq!(k.len(), ACTIVITY_KEEP);
    assert_eq!(k[0], "new");
}

#[test]
fn changed_event_before_open_is_ignored() {
    let mut s = state(true);
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ActivityChanged(item("a", "1.1", true))),
    );
    assert!(s.activity.is_none());
    assert!(!has(&fx, Changed::Activity));
}

#[test]
fn fake_provider_serves_and_marks() {
    let caps = Capabilities {
        activity: true,
        ..Capabilities::default()
    };
    let p = FakeProvider::new("w1", uid("me")).with_capabilities(caps);
    p.set_activity(vec![item("a", "1.1", true), item("b", "2.2", true)]);
    let page = futures::executor::block_on(p.activity(None)).unwrap();
    let k: Vec<_> = page.items.iter().map(|i| i.key.to_string()).collect();
    assert_eq!(k, ["b", "a"]);
    assert!(page.next.is_none());
    futures::executor::block_on(p.mark_activity_read(&page.items[1])).unwrap();
    let page = futures::executor::block_on(p.activity(None)).unwrap();
    assert!(!page.items[1].unread && page.items[0].unread);
    assert!(p.calls().iter().any(
        |c| matches!(c, domain::test_support::Call::MarkActivityRead { key } if &**key == "a")
    ));
    p.fail_next(Op::Activity, ProviderError::Network("x".into()));
    assert!(futures::executor::block_on(p.activity(None)).is_err());
}

#[test]
fn fake_provider_without_caps_is_unsupported() {
    let p = FakeProvider::new("w1", uid("me"));
    assert!(futures::executor::block_on(p.activity(None)).is_err());
}
