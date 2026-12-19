//! Row layout of the timeline: day separators, grouping, the "New" marker and
//! the top edge, decided once for every host (desktop and phones).

use std::sync::Arc;

use domain::test_support::{cid, cmid, conv, msg, ts, uid};
use domain::timeline::{DayLabel, HistoryStatus, RowLayout, TopEdge, history_status, layout};
use domain::{
    Bootstrap, DeliveryState, HistoryPage, Input, Message, MessageTs, WorkspaceState, reduce,
};
use jiff::tz::TimeZone;
use settings::WorkspaceKey;

const DAY: i64 = 86_400;
/// A UTC midnight (2023-11-14).
const MIDNIGHT: i64 = 19_675 * DAY;
const NOON: i64 = MIDNIGHT + 12 * 3600;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "general")],
            members: vec![],
        }),
    );
    s
}

fn at(secs: i64) -> String {
    format!("{secs}.000000")
}

fn by(who: &str, secs: i64) -> Message {
    let mut m = msg("C1", &at(secs), "hi");
    m.author = Some(uid(who));
    m
}

fn load(s: &mut WorkspaceState, msgs: Vec<Message>, has_more: bool) {
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: msgs,
                has_more,
                thread_read: None,
            },
        },
    );
}

fn run(s: &WorkspaceState, marker: Option<&MessageTs>, now: i64) -> (Vec<RowLayout>, TopEdge) {
    let c = cid("C1");
    layout(
        s.windows.get(&c),
        history_status(s, &c),
        marker,
        s.self_user.as_ref(),
        &TimeZone::UTC,
        now,
    )
}

fn days(rows: &[RowLayout]) -> Vec<Option<DayLabel>> {
    rows.iter().map(|r| r.lead.day).collect()
}

#[test]
fn no_window_is_loading_until_the_first_page_fails() {
    let mut s = state();
    assert_eq!(run(&s, None, NOON), (vec![], TopEdge::Loading));
    s.begin_history(&cid("C1"));
    assert!(history_status(&s, &cid("C1")).pending);
    assert_eq!(run(&s, None, NOON).1, TopEdge::Loading);
    let h = HistoryStatus {
        pending: false,
        failed: true,
        loading_older: false,
    };
    let (rows, top) = layout(None, h, None, None, &TimeZone::UTC, NOON);
    assert!(rows.is_empty());
    assert_eq!(top, TopEdge::Failed);
}

#[test]
fn a_loaded_empty_window_is_empty() {
    let mut s = state();
    load(&mut s, vec![], false);
    assert_eq!(run(&s, None, NOON), (vec![], TopEdge::Empty));
}

#[test]
fn the_top_edge_follows_history_above_the_window() {
    let mut s = state();
    load(&mut s, vec![by("u2", NOON)], true);
    assert_eq!(run(&s, None, NOON).1, TopEdge::LoadOlder);
    let h = HistoryStatus {
        loading_older: true,
        ..history_status(&s, &cid("C1"))
    };
    let (_, top) = layout(
        s.windows.get(&cid("C1")),
        h,
        None,
        None,
        &TimeZone::UTC,
        NOON,
    );
    assert_eq!(top, TopEdge::LoadingOlder);
    let mut s = state();
    load(&mut s, vec![by("u2", NOON)], false);
    assert_eq!(run(&s, None, NOON).1, TopEdge::Intro);
}

#[test]
fn a_day_separator_sits_above_the_first_message_of_each_local_day() {
    let mut s = state();
    load(
        &mut s,
        vec![
            by("u2", NOON - 3 * DAY),
            by("u2", NOON - 3 * DAY + 60),
            by("u2", NOON - DAY),
            by("u2", NOON),
        ],
        false,
    );
    let (rows, _) = run(&s, None, NOON);
    assert_eq!(
        days(&rows),
        [
            Some(DayLabel::On(NOON - 3 * DAY)),
            None,
            Some(DayLabel::Yesterday),
            Some(DayLabel::Today),
        ]
    );
}

#[test]
fn a_pending_row_adds_no_out_of_order_day() {
    let mut s = state();
    s.self_user = Some(uid("me"));
    load(&mut s, vec![by("u2", NOON)], false);
    // Queued with a clock a day behind the newest confirmed row.
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("C1"),
            text: Arc::from("late"),
            thread: None,
            id: cmid("a"),
            now: ts(&at(NOON - DAY)),
            now_ms: (NOON - DAY) * 1000,
        },
    );
    let w = s.windows.get(&cid("C1")).unwrap();
    assert_eq!(w.messages().len(), 2);
    assert_ne!(w.messages()[1].state, DeliveryState::Delivered);
    let (rows, _) = run(&s, None, NOON);
    assert_eq!(days(&rows), [Some(DayLabel::Today), None]);
}

#[test]
fn rows_group_by_author_within_the_window() {
    let mut s = state();
    load(
        &mut s,
        vec![
            by("u2", NOON),
            by("u2", NOON + 60),
            by("u3", NOON + 120),
            by("u3", NOON + 120 + 6 * 60),
        ],
        false,
    );
    let (rows, _) = run(&s, None, NOON);
    let grouped: Vec<bool> = rows.iter().map(|r| r.grouped).collect();
    assert_eq!(grouped, [false, true, false, false]);
}

#[test]
fn a_notice_or_a_broadcast_breaks_the_group() {
    let mut s = state();
    let mut notice = by("u2", NOON + 60);
    notice.notice = true;
    let mut cast = by("u2", NOON + 180);
    cast.broadcast = true;
    load(
        &mut s,
        vec![
            by("u2", NOON),
            notice,
            by("u2", NOON + 120),
            cast,
            by("u2", NOON + 240),
        ],
        false,
    );
    let (rows, _) = run(&s, None, NOON);
    let grouped: Vec<bool> = rows.iter().map(|r| r.grouped).collect();
    // The notice is headerless; nothing groups under it or under a broadcast.
    assert_eq!(grouped, [false, true, false, false, false]);
}

#[test]
fn new_marker_sits_on_the_first_unread_from_someone_else() {
    let mut s = state();
    let mut own = by("me", NOON + 10);
    own.author = Some(uid("me"));
    load(
        &mut s,
        vec![
            by("u2", NOON),
            own,
            by("u2", NOON + 20),
            by("u2", NOON + 30),
        ],
        false,
    );
    let read = ts(&at(NOON));
    let (rows, _) = run(&s, Some(&read), NOON);
    let new: Vec<bool> = rows.iter().map(|r| r.lead.new).collect();
    assert_eq!(new, [false, false, true, false]);
}

#[test]
fn new_marker_skips_unconfirmed_rows() {
    let mut s = state();
    load(&mut s, vec![by("u2", NOON)], false);
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("C1"),
            text: Arc::from("mine"),
            thread: None,
            id: cmid("a"),
            now: ts(&at(NOON + 5)),
            now_ms: (NOON + 5) * 1000,
        },
    );
    let read = ts(&at(NOON - 10));
    let (rows, _) = run(&s, Some(&read), NOON);
    assert!(rows[0].lead.new);
    assert!(!rows[1].lead.new);
    let read = ts(&at(NOON));
    let (rows, _) = run(&s, Some(&read), NOON);
    assert!(rows.iter().all(|r| !r.lead.new));
}

#[test]
fn new_marker_waits_until_the_window_reaches_the_read_ts() {
    let mut s = state();
    load(&mut s, vec![by("u2", NOON + 20), by("u2", NOON + 30)], true);
    let read = ts(&at(NOON));
    let (rows, _) = run(&s, Some(&read), NOON);
    assert!(rows.iter().all(|r| !r.lead.new), "unread start unknown");
    // History runs out: the first row is the first unread.
    let mut s = state();
    load(
        &mut s,
        vec![by("u2", NOON + 20), by("u2", NOON + 30)],
        false,
    );
    let (rows, _) = run(&s, Some(&read), NOON);
    assert!(rows[0].lead.new);
}

#[test]
fn the_layout_follows_the_window_after_an_older_page() {
    let mut s = state();
    load(&mut s, vec![by("u2", NOON), by("u2", NOON + 10)], true);
    assert_eq!(run(&s, None, NOON).0.len(), 2);
    reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("C1"),
            before: ts(&at(NOON)),
            page: HistoryPage {
                messages: vec![by("u2", NOON - 20), by("u2", NOON - 10)],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let (rows, top) = run(&s, None, NOON);
    assert_eq!(rows.len(), 4);
    assert_eq!(top, TopEdge::Intro);
    assert!(!rows[0].grouped);
    assert!(rows[1].grouped);
}

#[test]
fn day_labels_roll_at_midnight() {
    let mut s = state();
    load(&mut s, vec![by("u2", NOON)], false);
    assert_eq!(days(&run(&s, None, NOON).0), [Some(DayLabel::Today)]);
    let next = MIDNIGHT + DAY + 60;
    assert_eq!(days(&run(&s, None, next).0), [Some(DayLabel::Yesterday)]);
    let later = MIDNIGHT + 2 * DAY + 60;
    assert_eq!(days(&run(&s, None, later).0), [Some(DayLabel::On(NOON))]);
}
