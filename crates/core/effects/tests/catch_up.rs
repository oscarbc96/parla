//! The bookkeeping around a catch-up.

use std::collections::HashMap;

use domain::sync::{CatchUp, CatchUpResult};
use domain::test_support::{cid, ts};
use domain::{ConversationCounts, Input, ProviderError};
use effects::catch_up::{CatchUpQueue, Tag, merge_min, settled, take_planned};

fn counts(c: &str, latest: Option<&str>) -> ConversationCounts {
    ConversationCounts {
        conversation: cid(c),
        latest: latest.map(ts),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }
}

#[test]
fn the_older_start_wins_a_merge() {
    let mut into = HashMap::from([(cid("a"), ts("5.000000")), (cid("b"), ts("2.000000"))]);
    let from = HashMap::from([(cid("a"), ts("3.000000")), (cid("c"), ts("9.000000"))]);
    merge_min(&mut into, &from);
    assert_eq!(into[&cid("a")], ts("3.000000"));
    assert_eq!(into[&cid("b")], ts("2.000000"));
    assert_eq!(into[&cid("c")], ts("9.000000"));
}

#[test]
fn only_planned_members_lose_their_start() {
    let mut starts = HashMap::from([
        (cid("a"), ts("1.000000")),
        (cid("b"), ts("1.000000")),
        (cid("c"), ts("1.000000")),
    ]);
    let all = [
        counts("a", Some("2.000000")),
        counts("b", None),
        counts("c", Some("2.000000")),
    ];
    take_planned(&mut starts, &all, |c| *c != cid("c"));
    assert!(!starts.contains_key(&cid("a")), "planned");
    assert!(starts.contains_key(&cid("b")), "no latest: nothing planned");
    assert!(starts.contains_key(&cid("c")), "not a member");
}

#[test]
fn a_job_that_did_not_answer_is_a_failure() {
    let job = CatchUp {
        conversation: cid("a"),
        after: ts("1.000000"),
    };
    let done = CatchUpResult {
        conversation: cid("a"),
        after: ts("1.000000"),
        messages: Vec::new(),
        gap: None,
    };
    assert!(matches!(
        settled(&job, Some(Ok(done.clone())), true),
        Input::CaughtUp(_)
    ));
    assert!(matches!(
        settled(&job, Some(Ok(done)), false),
        Input::OutdatedCaughtUp(_)
    ));
    for out in [None, Some(Err(ProviderError::Network("down".into())))] {
        assert!(matches!(
            settled(&job, out, true),
            Input::CatchUpFailed { after, .. } if after == ts("1.000000")
        ));
    }
}

fn job(c: &str, after: &str) -> CatchUp {
    CatchUp {
        conversation: cid(c),
        after: ts(after),
    }
}

fn drain(q: &mut CatchUpQueue) -> Vec<CatchUp> {
    std::iter::from_fn(|| q.pop().map(|(j, ())| j)).collect()
}

#[test]
fn a_conversation_pending_twice_is_one_job_from_the_older_start() {
    let mut q = CatchUpQueue::default();
    q.push(job("a", "5.000000"), ());
    q.push(job("b", "1.000000"), ());
    q.push(job("a", "3.000000"), ());
    q.push(job("a", "9.000000"), ());
    assert_eq!(q.len(), 2);
    assert_eq!(
        drain(&mut q),
        vec![job("a", "3.000000"), job("b", "1.000000")],
        "FIFO by first push, older start kept"
    );
}

#[test]
fn a_job_the_runner_took_is_not_merged_with() {
    let mut q = CatchUpQueue::default();
    q.push(job("a", "5.000000"), ());
    assert!(q.start());
    assert_eq!(q.pop().map(|(j, ())| j), Some(job("a", "5.000000")));
    q.push(job("a", "7.000000"), ());
    assert_eq!(q.len(), 1);
    assert_eq!(q.pop().map(|(j, ())| j), Some(job("a", "7.000000")));
}

#[test]
fn one_runner_at_a_time() {
    let mut q = CatchUpQueue::<()>::default();
    assert!(!q.start(), "nothing pending, nothing to run");
    q.push(job("a", "1.000000"), ());
    assert!(q.start());
    q.push(job("b", "1.000000"), ());
    assert!(!q.start(), "a runner is running");
    assert!(q.pop().is_some());
    assert!(q.pop().is_some());
    assert!(
        q.is_running(),
        "still running until the pop that finds it empty"
    );
    assert!(q.pop().is_none());
    assert!(!q.is_running());
    q.push(job("c", "1.000000"), ());
    assert!(q.start(), "idle again");
}

#[test]
fn clear_stops_the_runner_and_drops_the_jobs() {
    let mut q = CatchUpQueue::<()>::default();
    q.push(job("a", "1.000000"), ());
    assert!(q.start());
    q.clear();
    assert!(q.is_empty() && !q.is_running());
    assert!(q.pop().is_none());
}

#[test]
fn tags_merge_with_their_jobs() {
    #[derive(Debug, PartialEq)]
    struct Sum(u32);
    impl Tag for Sum {
        fn merge(self, newer: Self) -> Self {
            Sum(self.0 + newer.0)
        }
    }
    let mut q = CatchUpQueue::default();
    q.push(job("a", "2.000000"), Sum(1));
    q.push(job("a", "1.000000"), Sum(2));
    assert_eq!(q.pop(), Some((job("a", "1.000000"), Sum(3))));
}

#[test]
fn the_queue_never_holds_more_than_one_job_per_conversation() {
    let mut q = CatchUpQueue::default();
    for round in 0..50 {
        for c in ["a", "b", "c"] {
            q.push(job(c, &format!("{}.000000", round + 1)), ());
        }
    }
    assert_eq!(q.len(), 3);
}
