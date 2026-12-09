//! The bookkeeping around a catch-up.

use std::collections::HashMap;

use domain::sync::{CatchUp, CatchUpResult};
use domain::test_support::{cid, ts};
use domain::{ConversationCounts, Input, ProviderError};
use effects::catch_up::{merge_min, settled, take_planned};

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
    assert!(matches!(settled(&job, Some(Ok(done))), Input::CaughtUp(_)));
    for out in [None, Some(Err(ProviderError::Network("down".into())))] {
        assert!(matches!(
            settled(&job, out),
            Input::CatchUpFailed { after, .. } if after == ts("1.000000")
        ));
    }
}
