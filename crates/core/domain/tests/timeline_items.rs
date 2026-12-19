//! The flat timeline (dividers and rows in drawing order), its keys and the
//! next moment a clock-derived text changes: shared by every host.

use std::collections::HashSet;
use std::sync::Arc;

use domain::test_support::{cid, cmid, conv, member, msg, ts, uid};
use domain::timeline::{
    DayLabel, Item, Lead, RowLayout, history_status, items, layout, load_error_hint,
    load_error_title, next_change, retry_text,
};
use domain::{
    Bootstrap, HistoryPage, Input, Message, MessageTs, ProviderEvent, Status, WorkspaceState,
    reduce,
};
use i18n::Localizer;
use jiff::tz::TimeZone;
use settings::WorkspaceKey;

const DAY: i64 = 86_400;
/// A UTC midnight (2023-11-14).
const MIDNIGHT: i64 = 19_675 * DAY;
const NOON: i64 = MIDNIGHT + 12 * 3600;

fn state(members: Vec<domain::Member>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "general")],
            members,
        }),
    );
    s
}

fn at(secs: i64) -> String {
    format!("{secs}.000000")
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

/// Shapes of the items, to compare orders: `D` day, `N` new, `M` message.
fn shape(list: &[Item]) -> String {
    list.iter()
        .map(|i| match i {
            Item::Day { .. } => 'D',
            Item::New => 'N',
            Item::Message { .. } => 'M',
        })
        .collect()
}

fn keys(s: &WorkspaceState, marker: Option<&MessageTs>, now: i64) -> Vec<String> {
    let c = cid("C1");
    let tz = TimeZone::UTC;
    let w = s.windows.get(&c).unwrap();
    let (rows, _) = layout(
        Some(w),
        history_status(s, &c),
        marker,
        s.self_user.as_ref(),
        &tz,
        now,
    );
    items(w.messages(), &rows, &tz)
        .iter()
        .map(|i| i.key().to_string())
        .collect()
}

#[test]
fn the_day_divider_is_above_the_new_divider_above_the_row() {
    let mut s = state(vec![]);
    load(
        &mut s,
        vec![
            msg("C1", &at(NOON), "a"),
            msg("C1", &at(NOON + DAY), "b"),
            msg("C1", &at(NOON + DAY + 1), "c"),
        ],
        false,
    );
    let c = cid("C1");
    let tz = TimeZone::UTC;
    let w = s.windows.get(&c).unwrap();
    let marker = ts(&at(NOON));
    let (rows, _) = layout(
        Some(w),
        history_status(&s, &c),
        Some(&marker),
        s.self_user.as_ref(),
        &tz,
        NOON + DAY,
    );
    let list = items(w.messages(), &rows, &tz);
    assert_eq!(shape(&list), "DMDNMM");
    let Item::Day { date, label } = list[2] else {
        panic!("a day divider");
    };
    assert_eq!(date.to_string(), "2023-11-15");
    assert_eq!(label, DayLabel::Today);
    let Item::Day { label, .. } = list[0] else {
        panic!("a day divider");
    };
    assert_eq!(label, DayLabel::Yesterday);
}

#[test]
fn keys_are_unique_and_never_a_raw_ts() {
    let mut s = state(vec![]);
    load(
        &mut s,
        vec![
            msg("C1", &at(NOON), "a"),
            msg("C1", &at(NOON + DAY), "b"),
            msg("C1", &at(NOON + DAY + 1), "c"),
        ],
        false,
    );
    let k = keys(&s, Some(&ts(&at(NOON))), NOON + DAY);
    assert_eq!(
        k,
        vec![
            "d/2023-11-14".to_string(),
            format!("m/{}", at(NOON)),
            "d/2023-11-15".to_string(),
            "new".to_string(),
            format!("m/{}", at(NOON + DAY)),
            format!("m/{}", at(NOON + DAY + 1)),
        ]
    );
    assert_eq!(k.iter().collect::<HashSet<_>>().len(), k.len());
    assert!(k.iter().all(|k| *k != at(NOON)));
}

#[test]
fn a_day_key_survives_midnight_while_its_label_changes() {
    let mut s = state(vec![]);
    load(&mut s, vec![msg("C1", &at(NOON), "a")], false);
    let c = cid("C1");
    let tz = TimeZone::UTC;
    let w = s.windows.get(&c).unwrap();
    let day = |now: i64| {
        let (rows, _) = layout(Some(w), history_status(&s, &c), None, None, &tz, now);
        let list = items(w.messages(), &rows, &tz);
        let Item::Day { label, .. } = list[0] else {
            panic!("a day divider");
        };
        (list[0].key().to_string(), label)
    };
    assert_eq!(day(NOON + 1), ("d/2023-11-14".to_string(), DayLabel::Today));
    assert_eq!(
        day(NOON + DAY),
        ("d/2023-11-14".to_string(), DayLabel::Yesterday)
    );
    let (key, label) = day(NOON + 5 * DAY);
    assert_eq!(key, "d/2023-11-14");
    assert!(matches!(label, DayLabel::On(_)));
}

#[test]
fn no_new_divider_before_the_window_reaches_the_marker() {
    let mut s = state(vec![]);
    load(&mut s, vec![msg("C1", &at(NOON), "a")], true);
    let older = ts(&at(MIDNIGHT - DAY));
    let k = keys(&s, Some(&older), NOON);
    assert!(!k.contains(&"new".to_string()));
    // With nothing older left the marker is reached: New above the row.
    let mut s = state(vec![]);
    load(&mut s, vec![msg("C1", &at(NOON), "a")], false);
    assert!(keys(&s, Some(&older), NOON).contains(&"new".to_string()));
}

#[test]
fn a_sent_row_keeps_its_client_key_through_the_reducer_echo() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: false }),
    );
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("C1"),
            text: Arc::from("hello"),
            thread: None,
            id: cmid("c-1"),
            now: ts(&at(NOON)),
            now_ms: NOON * 1000,
        },
    );
    let message_keys = |s: &WorkspaceState| -> Vec<String> {
        keys(s, None, NOON)
            .into_iter()
            .filter(|k| !k.starts_with("d/"))
            .collect()
    };
    assert_eq!(message_keys(&s), vec!["c/c-1".to_string()]);
    // The server's copy arrives under its own ts, without our client id.
    let mut echo = msg("C1", &at(NOON + 5), "hello");
    echo.author = Some(uid("me"));
    reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(echo)));
    assert_eq!(message_keys(&s), vec!["c/c-1".to_string()]);
}

#[test]
fn a_day_key_is_the_local_civil_day_in_the_zone() {
    // 23:30 UTC on 2023-11-14 is already the 15th in Tokyo (UTC+9).
    let secs = MIDNIGHT + 23 * 3600 + 1800;
    let m = msg("C1", &at(secs), "a");
    let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
    let rows = [RowLayout {
        lead: Lead {
            day: Some(DayLabel::Today),
            new: false,
        },
        grouped: false,
    }];
    let list = items(std::slice::from_ref(&m), &rows, &tokyo);
    assert_eq!(list[0].key().to_string(), "d/2023-11-15");
    let list = items(std::slice::from_ref(&m), &rows, &TimeZone::UTC);
    assert_eq!(list[0].key().to_string(), "d/2023-11-14");
}

#[test]
fn a_message_without_a_row_gets_the_default_layout() {
    let msgs = [msg("C1", &at(NOON), "a")];
    let list = items(&msgs, &[], &TimeZone::UTC);
    assert_eq!(shape(&list), "M");
}

fn status_member(expires: Option<i64>) -> domain::Member {
    let mut m = member("u2", "Ann");
    m.status = Some(Status {
        emoji: None,
        text: Arc::from("away"),
        expires,
    });
    m
}

#[test]
fn next_change_is_the_earliest_status_expiry_before_midnight() {
    let now = NOON + 60;
    let mut s = state(vec![status_member(Some(now + 100))]);
    load(&mut s, vec![msg("C1", &at(NOON), "a")], false);
    let w = s.windows.get(&cid("C1")).unwrap();
    let got = next_change(w, |u| s.members.get(u), false, now, &TimeZone::UTC);
    assert_eq!(got, Some(now + 100));
    // An expired status does not count: the next midnight does.
    let mut s = state(vec![status_member(Some(now - 1))]);
    load(&mut s, vec![msg("C1", &at(NOON), "a")], false);
    let w = s.windows.get(&cid("C1")).unwrap();
    let got = next_change(w, |u| s.members.get(u), false, now, &TimeZone::UTC);
    assert_eq!(got, Some(MIDNIGHT + DAY));
}

#[test]
fn next_change_follows_thread_summaries_only_with_threads() {
    let now = NOON + 60;
    let mut root = msg("C1", &at(NOON), "a");
    root.reply_count = 2;
    root.latest_reply = Some(ts(&at(now - 10)));
    let mut s = state(vec![]);
    load(&mut s, vec![root], false);
    let w = s.windows.get(&cid("C1")).unwrap();
    let tz = TimeZone::UTC;
    assert_eq!(
        next_change(w, |u| s.members.get(u), true, now, &tz),
        Some(now - 10 + 60)
    );
    assert_eq!(
        next_change(w, |u| s.members.get(u), false, now, &tz),
        Some(MIDNIGHT + DAY)
    );
}

#[test]
fn next_change_of_an_empty_window_sets_no_timer() {
    let mut s = state(vec![]);
    load(&mut s, vec![], false);
    let w = s.windows.get(&cid("C1")).unwrap();
    assert_eq!(
        next_change(w, |u| s.members.get(u), true, NOON, &TimeZone::UTC),
        None
    );
}

#[test]
fn the_load_error_texts_are_localised() {
    let loc =
        |c: &str| Localizer::new(vec![c.parse().unwrap(), "en".parse().unwrap()], &[]).unwrap();
    assert_eq!(load_error_title(&loc("en")), "Couldn't load messages");
    assert_eq!(
        load_error_hint(&loc("en")),
        "Check your connection, then try again."
    );
    assert_eq!(retry_text(&loc("en")), "Retry");
    assert_eq!(retry_text(&loc("es")), "Reintentar");
    assert_eq!(retry_text(&loc("ca")), "Torna-ho a provar");
}
