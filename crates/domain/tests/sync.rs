use std::collections::HashMap;

use domain::sync::{self, CATCH_UP_MAX_PAGES, CatchUp, CatchUpResult, Older};
use domain::test_support::{Call, FakeProvider, cid, conv, msg, ts, uid};
use domain::*;
use futures::executor::block_on;
use settings::WorkspaceKey;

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

fn stored(v: &[(&str, &str)]) -> HashMap<ConversationId, MessageTs> {
    v.iter().map(|(c, t)| (cid(c), ts(t))).collect()
}

#[test]
fn plan_skips_unchanged_and_unstored() {
    let st = stored(&[("a", "5.000000"), ("b", "5.000000")]);
    let remote = [
        counts("a", Some("9.000000")),
        counts("b", Some("5.000000")),
        counts("c", Some("9.000000")),
    ];
    let jobs = sync::plan(&st, &remote, |_| true);
    assert_eq!(
        jobs,
        vec![CatchUp {
            conversation: cid("a"),
            after: ts("5.000000")
        }]
    );
}

#[test]
fn plan_skips_non_members() {
    let st = stored(&[("a", "5.000000"), ("b", "5.000000")]);
    let remote = [counts("a", Some("9.000000")), counts("b", Some("9.000000"))];
    let jobs = sync::plan(&st, &remote, |c| *c == cid("b"));
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].conversation, cid("b"));
}

fn fake(n: u32) -> FakeProvider {
    let f = FakeProvider::new("w1", uid("me"));
    f.add_conversation(conv("c1", "general"));
    for i in 1..=n {
        f.add_message(msg("c1", &format!("{i}.000000"), "x"));
    }
    f
}

fn history_calls(f: &FakeProvider) -> usize {
    f.calls()
        .iter()
        .filter(|c| matches!(c, Call::HistoryBetween { .. }))
        .count()
}

#[test]
fn short_offline_fetches_all_without_gap() {
    let f = fake(40);
    let job = CatchUp {
        conversation: cid("c1"),
        after: ts("10.000000"),
    };
    let r = block_on(sync::run(&f, job)).unwrap();
    assert_eq!(r.messages.len(), 30);
    assert!(r.gap.is_none());
    assert_eq!(history_calls(&f), 1);
    assert!(r.messages.windows(2).all(|w| w[0].id.ts < w[1].id.ts));
}

#[test]
fn long_offline_records_gap() {
    let f = fake(2000);
    let job = CatchUp {
        conversation: cid("c1"),
        after: ts("1.000000"),
    };
    let r = block_on(sync::run(&f, job)).unwrap();
    assert_eq!(history_calls(&f), CATCH_UP_MAX_PAGES as usize);
    assert_eq!(r.messages.len(), 500);
    let gap = r.gap.unwrap();
    assert_eq!(gap.after, ts("1.000000"));
    assert_eq!(gap.before, ts("1501.000000"));
    assert_eq!(r.messages[0].id.ts, ts("1501.000000"));
}

#[test]
fn older_crosses_gap_remotely() {
    let gaps = [Gap {
        conversation: cid("c1"),
        after: ts("10.000000"),
        before: ts("50.000000"),
    }];
    assert_eq!(
        sync::next_older(&ts("50.000000"), true, &gaps),
        Older::Remote {
            after: Some(ts("10.000000")),
            before: ts("50.000000")
        }
    );
}

#[test]
fn older_from_store_when_no_gap() {
    assert_eq!(sync::next_older(&ts("50.000000"), true, &[]), Older::Store);
    assert_eq!(
        sync::next_older(&ts("50.000000"), false, &[]),
        Older::Remote {
            after: None,
            before: ts("50.000000")
        }
    );
}

fn state_with_window() -> WorkspaceState {
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 50);
    reduce(&mut st, Input::Open(cid("c1")));
    st
}

#[test]
fn caught_up_merges_with_live_without_duplicates() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "5.000000", "x"))),
    );
    let fx = reduce(
        &mut st,
        Input::CaughtUp(CatchUpResult {
            conversation: cid("c1"),
            after: ts("1.000000"),
            messages: vec![
                msg("c1", "3.000000", "x"),
                msg("c1", "4.000000", "x"),
                msg("c1", "5.000000", "x"),
            ],
            gap: Some(Gap {
                conversation: cid("c1"),
                after: ts("1.000000"),
                before: ts("3.000000"),
            }),
        }),
    );
    let w: Vec<_> = st.windows[&cid("c1")]
        .messages()
        .iter()
        .map(|m| m.id.ts.0.to_string())
        .collect();
    assert_eq!(w, ["3.000000", "4.000000", "5.000000"]);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::AddGap(_))))
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::Messages { .. })))
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::MaybeNotify { .. })));
}

#[test]
fn caught_up_with_a_gap_replaces_the_old_window() {
    let mut st = state_with_window();
    for t in ["1.000000", "2.000000"] {
        reduce(
            &mut st,
            Input::Provider(ProviderEvent::MessagePosted(msg("c1", t, "old"))),
        );
    }
    reduce(
        &mut st,
        Input::CaughtUp(CatchUpResult {
            conversation: cid("c1"),
            after: ts("2.000000"),
            messages: vec![msg("c1", "8.000000", "new"), msg("c1", "9.000000", "new")],
            gap: Some(Gap {
                conversation: cid("c1"),
                after: ts("2.000000"),
                before: ts("8.000000"),
            }),
        }),
    );
    let w = &st.windows[&cid("c1")];
    let got: Vec<_> = w.messages().iter().map(|m| m.id.ts.0.to_string()).collect();
    assert_eq!(got, ["8.000000", "9.000000"]);
    assert!(w.has_more_before());
}

fn closed(fx: &[Effect]) -> Gap {
    fx.iter()
        .find_map(|e| match e {
            Effect::Persist(PersistOp::CloseGap(g)) => Some(g.clone()),
            _ => None,
        })
        .expect("CloseGap")
}

#[test]
fn filled_gap_is_closed() {
    let mut st = state_with_window();
    let fx = reduce(
        &mut st,
        Input::GapPageLoaded {
            conversation: cid("c1"),
            after: Some(ts("1.000000")),
            before: ts("4.000000"),
            page: HistoryPage {
                messages: vec![msg("c1", "3.000000", "x"), msg("c1", "2.000000", "x")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let g = closed(&fx);
    assert_eq!((g.after, g.before), (ts("1.000000"), ts("4.000000")));
    // A page that stops short closes only what it covered.
    let fx = reduce(
        &mut st,
        Input::GapPageLoaded {
            conversation: cid("c1"),
            after: Some(ts("1.000000")),
            before: ts("9.000000"),
            page: HistoryPage {
                messages: vec![msg("c1", "6.000000", "x")],
                has_more: true,
                thread_read: None,
            },
        },
    );
    let g = closed(&fx);
    assert_eq!((g.after, g.before), (ts("6.000000"), ts("9.000000")));
}

#[test]
fn store_page_stops_at_a_gap_under_the_oldest_held() {
    let gaps = [Gap {
        conversation: cid("c1"),
        after: ts("12.000000"),
        before: ts("100.000000"),
    }];
    // Newest first, as the store returns it: 149..100 then the island.
    let mut page: Vec<Message> = [149, 120, 100, 12, 11, 10]
        .iter()
        .map(|n| msg("c1", &format!("{n}.000000"), "x"))
        .collect();
    assert_eq!(sync::clip_at_gap(&mut page, &ts("150.000000"), &gaps), None);
    let kept: Vec<_> = page.iter().map(|m| m.id.ts.clone()).collect();
    assert_eq!(kept, [ts("149.000000"), ts("120.000000"), ts("100.000000")]);

    // Nothing stored above the gap: the remote fills it.
    let mut page = vec![msg("c1", "12.000000", "x")];
    assert_eq!(
        sync::clip_at_gap(&mut page, &ts("150.000000"), &gaps),
        Some(Older::Remote {
            after: Some(ts("12.000000")),
            before: ts("150.000000"),
        })
    );

    // A gap that ends at the oldest held message: the same answer as
    // `next_older`, the rows under it are not served.
    let mut page = vec![msg("c1", "12.000000", "x")];
    assert_eq!(
        sync::clip_at_gap(&mut page, &ts("100.000000"), &gaps),
        Some(Older::Remote {
            after: Some(ts("12.000000")),
            before: ts("100.000000"),
        })
    );
    // A gap over the oldest held message says nothing about older rows.
    let mut page = vec![msg("c1", "11.000000", "x")];
    assert_eq!(sync::clip_at_gap(&mut page, &ts("12.000000"), &gaps), None);
    assert_eq!(page.len(), 1);
}

#[test]
fn page_gaps_only_where_a_new_end_faces_a_stored_neighbour() {
    use domain::Above;
    let c = cid("c1");
    let g = |a: &str, b: &str| Gap {
        conversation: cid("c1"),
        after: ts(a),
        before: ts(b),
    };
    let near = sync::Neighbours {
        below: Some(ts("3.000000")),
        above: Some(ts("100.000000")),
        oldest_stored: false,
        newest_stored: false,
    };
    let (o, n) = (ts("10.000000"), ts("12.000000"));
    let both = sync::page_gaps(&c, &o, &n, true, &Above::Unknown, &near);
    assert_eq!(both.close, Some(g("10.000000", "12.000000")));
    assert_eq!(
        both.add,
        [g("3.000000", "10.000000"), g("12.000000", "100.000000")]
    );
    // Start of the conversation and the live end: nothing is missing.
    assert!(
        sync::page_gaps(&c, &o, &n, false, &Above::Live, &near)
            .add
            .is_empty()
    );
    // Fetched as the page right before the stored neighbour.
    let until = Above::Until(ts("100.000000"));
    let p = sync::page_gaps(&c, &o, &n, false, &until, &near);
    assert_eq!(p.close, Some(g("10.000000", "100.000000")));
    assert!(p.add.is_empty());
    // Fetched before a ts under the stored neighbour: the hole stays, from
    // the page's newest message (so that ts itself is fetched), and the
    // closed range stops there too: no piece overlaps the added gap.
    let until = Above::Until(ts("50.000000"));
    let p = sync::page_gaps(&c, &o, &n, false, &until, &near);
    assert_eq!(p.close, Some(g("10.000000", "12.000000")));
    assert_eq!(p.add, [g("12.000000", "100.000000")]);
    // Ends that were stored already keep what the store knew.
    let known = sync::Neighbours {
        oldest_stored: true,
        newest_stored: true,
        ..near
    };
    assert!(
        sync::page_gaps(&c, &o, &n, true, &Above::Unknown, &known)
            .add
            .is_empty()
    );
}

#[test]
fn page_span_ignores_thread_replies() {
    let mut reply = msg("c1", "99.000000", "r");
    reply.thread_root = Some(ts("5.000000"));
    let page = [
        msg("c1", "7.000000", "a"),
        reply,
        msg("c1", "5.000000", "b"),
    ];
    assert_eq!(
        sync::page_span(&page),
        Some((ts("5.000000"), ts("7.000000")))
    );
    assert_eq!(sync::page_span(&[]), None);
}

fn rows(c: &str, v: impl IntoIterator<Item = u32>) -> Vec<Message> {
    v.into_iter()
        .map(|n| msg(c, &format!("{n}.000000"), "x"))
        .collect()
}

fn tss(v: &[Message]) -> Vec<MessageTs> {
    v.iter().map(|m| m.id.ts.clone()).collect()
}

/// A page around a stored target, read from the store, stops at a hole on
/// either side instead of joining rows across it.
#[test]
fn stored_rows_around_a_target_stop_at_holes() {
    let gap = |a: &str, b: &str| Gap {
        conversation: cid("c1"),
        after: ts(a),
        before: ts(b),
    };
    let gaps = [
        gap("500.000000", "900.000000"),
        gap("300.000000", "470.000000"),
    ];
    let at = ts("480.000000");
    // Newer half: 481..500 then, past the hole, 900..904.
    let mut after = rows("c1", (481..=500).chain(900..=904));
    assert!(sync::clip_newer(&mut after, &at, &gaps));
    assert_eq!(after.len(), 20);
    assert_eq!(after.last().unwrap().id.ts, ts("500.000000"));
    // Older half, newest first: 479..470 then, past the hole, 300..296.
    let mut before = rows("c1", (470..=479).rev().chain((296..=300).rev()));
    assert!(sync::clip_older(&mut before, &at, &gaps));
    assert_eq!(before.len(), 10);
    assert_eq!(before.last().unwrap().id.ts, ts("470.000000"));
    // No hole on a side: untouched.
    let mut after = rows("c1", 901..=950);
    assert!(!sync::clip_newer(&mut after, &ts("900.000000"), &gaps));
    assert_eq!(after.len(), 50);
    let mut before = rows("c1", 201..=250);
    assert!(!sync::clip_older(&mut before, &ts("251.000000"), &gaps));
    assert_eq!(before.len(), 50);
}

/// More than a page of rows stored above an island: none of them follows
/// the island's newest message, so the store serves nothing.
#[test]
fn stored_rows_above_an_island_do_not_follow_it() {
    let gaps = [Gap {
        conversation: cid("c1"),
        after: ts("12.000000"),
        before: ts("100.000000"),
    }];
    let mut stored = rows("c1", 100..=150);
    assert!(sync::clip_newer(&mut stored, &ts("12.000000"), &gaps));
    assert!(stored.is_empty());
    // From inside the island its own rows still follow.
    let mut stored = rows("c1", (11..=12).chain(100..=148));
    assert!(sync::clip_newer(&mut stored, &ts("10.000000"), &gaps));
    assert_eq!(tss(&stored), [ts("11.000000"), ts("12.000000")]);
}

#[test]
fn newer_is_the_page_right_after_or_fails_when_out_of_reach() {
    let f = fake(12);
    let newer = |f: &FakeProvider, after: &str, until: Option<&str>| {
        block_on(sync::newer(
            f,
            &cid("c1"),
            &ts(after),
            until.map(ts).as_ref(),
            2,
        ))
        .unwrap()
    };
    let page = newer(&f, "1.000000", None).unwrap();
    assert_eq!(tss(&page.messages), [ts("2.000000"), ts("3.000000")]);
    assert!(page.has_more);
    let page = newer(&f, "10.000000", None).unwrap();
    assert_eq!(tss(&page.messages), [ts("11.000000"), ts("12.000000")]);
    assert!(!page.has_more);
    // 39 messages follow: 8 pages of 2 never reach the ones right after.
    let far = fake(40);
    assert!(newer(&far, "1.000000", None).is_none());
    // A hole whose upper end is known is paged from that end, not from the
    // newest message: the page right after is reached however far the live
    // end is, and no request leaves the hole.
    let page = newer(&far, "1.000000", Some("12.000000")).unwrap();
    assert_eq!(tss(&page.messages), [ts("2.000000"), ts("3.000000")]);
    assert!(page.has_more);
    let until = ts("12.000000");
    assert!(far.calls().iter().skip(8).all(|c| match c {
        Call::HistoryBetween { before, .. } => before.as_ref().is_some_and(|b| *b <= until),
        _ => true,
    }));
    // The last stretch of the hole: nothing more inside it.
    let page = newer(&far, "10.000000", Some("12.000000")).unwrap();
    assert_eq!(tss(&page.messages), [ts("11.000000")]);
    assert!(!page.has_more);
    // A hole wider than the paging bound stays out of reach.
    assert!(newer(&far, "1.000000", Some("30.000000")).is_none());
    assert_eq!(
        sync::hole_end(
            &ts("12.000000"),
            &[
                Gap {
                    conversation: cid("c1"),
                    after: ts("12.000000"),
                    before: ts("30.000000"),
                },
                Gap {
                    conversation: cid("c1"),
                    after: ts("3.000000"),
                    before: ts("8.000000"),
                },
            ]
        ),
        Some(ts("30.000000"))
    );
}

/// The oldest held message lies inside a recorded hole (a stored jump target
/// in the middle of a gap): the stored rows under the hole do not lead up to
/// it, so the remote is asked for the stretch between.
#[test]
fn store_page_does_not_join_from_inside_a_gap() {
    let gap = |a: &str, b: &str| Gap {
        conversation: cid("c1"),
        after: ts(a),
        before: ts(b),
    };
    let gaps = [gap("12.000000", "100.000000"), gap("3.000000", "8.000000")];
    let mut page: Vec<Message> = rows("c1", [12, 11, 10]);
    assert_eq!(
        sync::clip_at_gap(&mut page, &ts("50.000000"), &gaps),
        Some(Older::Remote {
            after: Some(ts("12.000000")),
            before: ts("50.000000"),
        })
    );
    assert!(page.is_empty());
}

#[test]
fn later_page_failing_keeps_earlier_pages_and_records_the_gap() {
    let f = fake(400);
    f.fail_after(
        domain::test_support::Op::HistoryBetween,
        2,
        ProviderError::Network("down".into()),
    );
    let job = CatchUp {
        conversation: cid("c1"),
        after: ts("1.000000"),
    };
    let r = block_on(sync::run(&f, job)).unwrap();
    assert_eq!(r.messages.len(), 200);
    assert_eq!(r.messages[0].id.ts, ts("201.000000"));
    let gap = r.gap.unwrap();
    assert_eq!(gap.after, ts("1.000000"));
    assert_eq!(gap.before, ts("201.000000"));
}

#[test]
fn first_page_failing_is_an_error() {
    let f = fake(40);
    f.fail_next(
        domain::test_support::Op::HistoryBetween,
        ProviderError::Network("down".into()),
    );
    let job = CatchUp {
        conversation: cid("c1"),
        after: ts("1.000000"),
    };
    assert!(block_on(sync::run(&f, job)).is_err());
}

fn failed(v: &[(&str, &str)]) -> sync::FailedJobs {
    let mut f = sync::FailedJobs::default();
    for (c, t) in v {
        f.fail(cid(c), ts(t));
    }
    f
}

#[test]
fn plan_starts_from_a_remembered_failed_job_older_than_stored() {
    // Live posts moved the stored latest to 20 past the hole after 5.
    let st = stored(&[("a", "20.000000"), ("b", "20.000000")]);
    let remote = [
        counts("a", Some("30.000000")),
        counts("b", Some("20.000000")),
    ];
    let f = failed(&[("a", "5.000000"), ("b", "5.000000")]);
    let jobs = sync::plan_retrying(&st, &remote, |_| true, &f);
    assert_eq!(
        jobs,
        vec![
            CatchUp {
                conversation: cid("a"),
                after: ts("5.000000")
            },
            CatchUp {
                conversation: cid("b"),
                after: ts("5.000000")
            },
        ]
    );
}

#[test]
fn plan_ignores_a_remembered_job_newer_than_stored() {
    let st = stored(&[("a", "5.000000")]);
    let remote = [counts("a", Some("30.000000"))];
    let f = failed(&[("a", "20.000000")]);
    let jobs = sync::plan_retrying(&st, &remote, |_| true, &f);
    assert_eq!(jobs[0].after, ts("5.000000"));
}

#[test]
fn plan_skips_a_failed_conversation_with_nothing_stored() {
    let st = stored(&[]);
    let remote = [counts("a", Some("30.000000"))];
    let f = failed(&[("a", "5.000000")]);
    assert!(sync::plan_retrying(&st, &remote, |_| true, &f).is_empty());
}

fn caught(after: &str, gap: Option<Gap>) -> Input {
    Input::CaughtUp(CatchUpResult {
        conversation: cid("c1"),
        after: ts(after),
        messages: vec![msg("c1", "40.000000", "x")],
        gap,
    })
}

fn added(fx: &[Effect]) -> Vec<Gap> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(PersistOp::AddGap(g)) => Some(g.clone()),
            _ => None,
        })
        .collect()
}

fn hole(after: &str, before: &str) -> Gap {
    Gap {
        conversation: cid("c1"),
        after: ts(after),
        before: ts(before),
    }
}

#[test]
fn a_newer_job_success_does_not_clear_an_older_failure() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::CatchUpFailed {
            conversation: cid("c1"),
            after: ts("5.000000"),
        },
    );
    // An overlapping sync's job that started at 20 succeeds.
    let fx = reduce(&mut st, caught("20.000000", None));
    assert_eq!(st.failed_catch_up.after(&cid("c1")), Some(&ts("5.000000")));
    // The hole under it is recorded so a restart does not lose it.
    assert_eq!(added(&fx), vec![hole("5.000000", "20.000000")]);
    // The retry from 5 clears it and closes the recorded hole.
    let fx = reduce(&mut st, caught("5.000000", None));
    assert_eq!(st.failed_catch_up.after(&cid("c1")), None);
    assert_eq!(closed(&fx), hole("5.000000", "20.000000"));
    // A third sync plans from the stored latest, not the old `after`.
    let jobs = sync::plan_retrying(
        &stored(&[("c1", "40.000000")]),
        &[counts("c1", Some("50.000000"))],
        |_| true,
        &st.failed_catch_up,
    );
    assert_eq!(jobs[0].after, ts("40.000000"));
}

#[test]
fn a_live_post_after_a_failed_job_records_the_hole_once() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::CatchUpFailed {
            conversation: cid("c1"),
            after: ts("5.000000"),
        },
    );
    let post = |t: &str| Input::Provider(ProviderEvent::MessagePosted(msg("c1", t, "x")));
    let fx = reduce(&mut st, post("9.000000"));
    assert_eq!(added(&fx), vec![hole("5.000000", "9.000000")]);
    let fx = reduce(&mut st, post("10.000000"));
    assert!(added(&fx).is_empty());
    // The in-memory retry is kept until a job covers it.
    assert_eq!(st.failed_catch_up.after(&cid("c1")), Some(&ts("5.000000")));
}

#[test]
fn a_later_page_session_error_is_not_swallowed() {
    let f = fake(400);
    f.fail_after(
        domain::test_support::Op::HistoryBetween,
        1,
        ProviderError::SessionExpired,
    );
    let job = CatchUp {
        conversation: cid("c1"),
        after: ts("1.000000"),
    };
    assert!(matches!(
        block_on(sync::run(&f, job)),
        Err(ProviderError::SessionExpired)
    ));
}

fn failed_input(after: &str) -> Input {
    Input::CatchUpFailed {
        conversation: cid("c1"),
        after: ts(after),
    }
}

#[test]
fn a_failure_landing_after_a_newer_message_is_held_records_the_hole() {
    let mut st = state_with_window();
    for t in ["9.000000", "12.000000"] {
        reduce(
            &mut st,
            Input::Provider(ProviderEvent::MessagePosted(msg("c1", t, "x"))),
        );
    }
    let fx = reduce(&mut st, failed_input("5.000000"));
    assert_eq!(added(&fx), vec![hole("5.000000", "9.000000")]);
    // Recorded once: a later post adds nothing.
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "13.000000", "x"))),
    );
    assert!(added(&fx).is_empty());
}

#[test]
fn a_failure_with_nothing_newer_held_records_nothing() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "3.000000", "x"))),
    );
    let fx = reduce(&mut st, failed_input("5.000000"));
    assert!(added(&fx).is_empty());
}

#[test]
fn a_gapless_retry_closes_the_recorded_gap() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "9.000000", "x"))),
    );
    reduce(&mut st, failed_input("5.000000"));
    let fx = reduce(&mut st, caught("5.000000", None));
    assert_eq!(closed(&fx), hole("5.000000", "9.000000"));
    assert_eq!(st.failed_catch_up.after(&cid("c1")), None);
}

#[test]
fn a_retry_hitting_its_page_limit_keeps_the_recorded_gap() {
    let mut st = state_with_window();
    reduce(
        &mut st,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "9.000000", "x"))),
    );
    reduce(&mut st, failed_input("5.000000"));
    let fx = reduce(
        &mut st,
        caught("5.000000", Some(hole("5.000000", "30.000000"))),
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::CloseGap(_))))
    );
    assert_eq!(added(&fx), vec![hole("5.000000", "30.000000")]);
}
