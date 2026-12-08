//! Read-marker requests of one conversation go out one at a time; the latest
//! one that arrived meanwhile goes next.

use domain::test_support::cid;
use domain::{MarkReadQueue, MessageTs};

fn ts(s: &str) -> MessageTs {
    MessageTs(s.into())
}

#[test]
fn the_first_request_goes_out_at_once() {
    let mut q = MarkReadQueue::default();
    assert_eq!(q.request(cid("c1"), ts("1.1")), Some(ts("1.1")));
}

#[test]
fn a_burst_keeps_only_the_latest_request() {
    let mut q = MarkReadQueue::default();
    assert!(q.request(cid("c1"), ts("1.1")).is_some());
    assert_eq!(q.request(cid("c1"), ts("2.1")), None);
    assert_eq!(q.request(cid("c1"), ts("3.1")), None);
    // The first ended: the latest goes, once.
    assert_eq!(q.settle(&cid("c1")), Some(ts("3.1")));
    // That one ended with nothing behind it: idle.
    assert_eq!(q.settle(&cid("c1")), None);
    assert!(q.is_idle());
}

#[test]
fn conversations_do_not_wait_for_each_other() {
    let mut q = MarkReadQueue::default();
    assert!(q.request(cid("c1"), ts("1.1")).is_some());
    assert_eq!(q.request(cid("c2"), ts("1.2")), Some(ts("1.2")));
    assert_eq!(q.settle(&cid("c1")), None);
    assert!(!q.is_idle());
    assert_eq!(q.settle(&cid("c2")), None);
    assert!(q.is_idle());
}

#[test]
fn an_idle_conversation_sends_again() {
    let mut q = MarkReadQueue::default();
    q.request(cid("c1"), ts("1.1"));
    q.settle(&cid("c1"));
    assert_eq!(q.request(cid("c1"), ts("2.1")), Some(ts("2.1")));
}
