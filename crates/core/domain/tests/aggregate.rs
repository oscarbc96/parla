use std::sync::Arc;

use domain::sync::CatchUpResult;
use domain::test_support::{cid, conv, msg, ts, uid};
use domain::{
    Bootstrap, ClientMsgId, ConversationCounts, Effect, Gap, HistoryPage, Input, Mention, Message,
    MessageTs, PersistOp, ProviderError, ProviderEvent, WorkspaceRef, WorkspaceState, all_mentions,
    all_scheduled, all_unreads, held_unread, reduce, unread_previews,
};
use settings::WorkspaceKey;

fn ws(id: &str, convs: Vec<domain::Conversation>) -> (WorkspaceKey, WorkspaceState) {
    let key = WorkspaceKey::new("fake", id);
    let mut s = WorkspaceState::new(key.clone(), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: convs,
            members: vec![],
        }),
    );
    (key, s)
}
fn refs(v: &[(WorkspaceKey, WorkspaceState)]) -> Vec<WorkspaceRef<'_>> {
    v.iter()
        .map(|(k, s)| WorkspaceRef { key: k, state: s })
        .collect()
}
fn unread(id: &str, name: &str, latest: &str, mentions: u32, muted: bool) -> domain::Conversation {
    let mut c = conv(id, name);
    c.unread = true;
    c.latest = Some(ts(latest));
    c.mentions = mentions;
    c.is_muted = muted;
    c
}

#[test]
fn all_unreads_mentions_first_then_latest() {
    let a = ws(
        "a",
        vec![
            unread("C1", "old", "1.000001", 0, false),
            unread("C2", "new", "9.000001", 0, false),
            unread("C3", "meant", "2.000001", 2, false),
            conv("C4", "read"),
        ],
    );
    let b = ws("b", vec![unread("C5", "other", "5.000001", 0, false)]);
    let v = [a, b];
    let rows = all_unreads(refs(&v));
    let names: Vec<&str> = rows.iter().map(|r| &*r.name).collect();
    assert_eq!(names, ["meant", "new", "other", "old"]);
    assert_eq!(rows[2].workspace, v[1].0);
}

#[test]
fn muted_only_with_mentions() {
    let a = ws(
        "a",
        vec![
            unread("C1", "quiet", "1.000001", 0, true),
            unread("C2", "loud", "2.000001", 1, true),
        ],
    );
    let v = [a];
    let rows = all_unreads(refs(&v));
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].name, "loud");
}

#[test]
fn all_mentions_lists_held_mentions_newest_first() {
    let mut c = conv("C1", "general");
    c.last_read = Some(ts("1.000001"));
    let (k, mut s) = ws("a", vec![c, conv("C2", "none")]);
    reduce(&mut s, Input::Open(cid("C1")));
    for (t, mine) in [
        ("1.000001", true),
        ("2.000001", true),
        ("3.000001", false),
        ("4.000001", true),
    ] {
        let mut m = msg("C1", t, "x");
        m.author = Some(uid("other"));
        if mine {
            m.mentions = Arc::from([Mention::User(uid("me"))]);
        }
        reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    }
    let v = [(k, s)];
    let out = all_mentions(refs(&v));
    assert_eq!(out.len(), 1);
    let ids: Vec<String> = out[0].1.iter().map(|m| m.ts.0.to_string()).collect();
    assert_eq!(ids, ["4.000001", "2.000001"]);
}

#[test]
fn all_scheduled_merges_workspaces_by_time_and_tags_local() {
    use domain::{LocalSchedule, LocalScheduleState, ScheduleId, ScheduledMessage};
    let (ka, mut a) = ws("a", vec![conv("C1", "x")]);
    let (kb, mut b) = ws("b", vec![conv("C2", "y")]);
    a.scheduled.push(ScheduledMessage {
        id: ScheduleId(Arc::from("S1")),
        conversation: cid("C1"),
        thread: None,
        text: Arc::from("late"),
        post_at: 3000,
    });
    b.scheduled.push(ScheduledMessage {
        id: ScheduleId(Arc::from("S2")),
        conversation: cid("C2"),
        thread: None,
        text: Arc::from("early"),
        post_at: 1000,
    });
    b.local_schedules.push(LocalSchedule {
        id: ScheduleId(Arc::from("L1")),
        conversation: cid("C2"),
        thread: None,
        text: Arc::from("middle"),
        files: vec![],
        post_at: 2000,
        created_ms: 0,
        state: LocalScheduleState::Pending,
    });
    let v = [(ka, a), (kb.clone(), b)];
    let out = all_scheduled(refs(&v));
    let texts: Vec<&str> = out.iter().map(|r| &*r.text).collect();
    assert_eq!(texts, ["early", "middle", "late"]);
    assert_eq!(out[0].workspace, kb);
    assert_eq!(
        out.iter().map(|r| r.local).collect::<Vec<_>>(),
        [false, true, false]
    );
}

#[test]
fn mark_read_input_clears_unread_and_asks_the_provider() {
    let (_, mut s) = ws("a", vec![unread("C1", "x", "5.000001", 2, false)]);
    let fx = reduce(
        &mut s,
        Input::MarkRead {
            conversation: cid("C1"),
            ts: ts("5.000001"),
        },
    );
    let c = &s.conversations[&cid("C1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
    assert_eq!(c.last_read, Some(ts("5.000001")));
    assert!(fx.iter().any(|e| matches!(
        e,
        domain::Effect::MarkRead { conversation, .. } if *conversation == cid("C1")
    )));
}

#[test]
fn all_mentions_skips_broadcasts_in_a_muted_conversation() {
    let mut c = conv("C1", "general");
    c.is_muted = true;
    c.last_read = Some(ts("1.000001"));
    let (k, mut s) = ws("a", vec![c]);
    reduce(&mut s, Input::Open(cid("C1")));
    let mut here = msg("C1", "2.000001", "x");
    here.author = Some(uid("other"));
    here.mentions = Arc::from([Mention::Broadcast(domain::Broadcast::Here)]);
    let mut direct = msg("C1", "3.000001", "x");
    direct.author = Some(uid("other"));
    direct.mentions = Arc::from([Mention::User(uid("me"))]);
    for m in [here, direct] {
        reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    }
    let v = [(k, s)];
    let out = all_mentions(refs(&v));
    let ids: Vec<String> = out[0].1.iter().map(|m| m.ts.0.to_string()).collect();
    assert_eq!(ids, ["3.000001"]);
}

#[test]
fn unread_previews_are_the_newest_held_after_last_read_oldest_first() {
    let mut c = unread("C1", "x", "5.000001", 0, false);
    c.last_read = Some(ts("1.000001"));
    let (_, mut s) = ws("a", vec![c, unread("C2", "y", "1.000001", 0, false)]);
    reduce(&mut s, Input::Open(cid("C1")));
    for t in ["1.000001", "2.000001", "3.000001", "4.000001", "5.000001"] {
        let mut m = msg("C1", t, "x");
        m.author = Some(uid("other"));
        reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    }
    // Opening marks the conversation read; set the marker back.
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
    let ids: Vec<String> = unread_previews(&s, &cid("C1"), 3)
        .iter()
        .map(|m| m.id.ts.0.to_string())
        .collect();
    assert_eq!(ids, ["3.000001", "4.000001", "5.000001"]);
    let two: Vec<String> = unread_previews(&s, &cid("C1"), 10)
        .iter()
        .map(|m| m.id.ts.0.to_string())
        .collect();
    assert_eq!(two.len(), 4, "only messages after last_read");
    assert!(
        unread_previews(&s, &cid("C2"), 3).is_empty(),
        "no held window"
    );
}

#[test]
fn unread_previews_skip_own_and_unsent_and_keep_mentions_of_muted() {
    let mut c = unread("C1", "x", "6.000001", 1, true);
    c.last_read = Some(ts("1.000001"));
    let (_, mut s) = ws("a", vec![c]);
    reduce(&mut s, Input::Open(cid("C1")));
    for (t, who, mention) in [
        ("2.000001", "other", false),
        ("3.000001", "other", true),
        ("4.000001", "me", false),
        ("5.000001", "other", false),
    ] {
        let mut m = msg("C1", t, "x");
        m.author = Some(uid(who));
        if mention {
            m.mentions = Arc::from([Mention::User(uid("me"))]);
        }
        reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    }
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
    let ids = |s: &WorkspaceState| -> Vec<String> {
        unread_previews(s, &cid("C1"), 3)
            .iter()
            .map(|m| m.id.ts.0.to_string())
            .collect()
    };
    assert_eq!(
        ids(&s),
        ["3.000001"],
        "a muted row previews its mention only"
    );
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.is_muted = false;
    }
    assert_eq!(
        ids(&s),
        ["2.000001", "3.000001", "5.000001"],
        "never my own messages"
    );
    let mut pending = msg("C1", "7.000001", "sending");
    pending.author = Some(uid("other"));
    pending.state = domain::DeliveryState::Pending;
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(pending)),
    );
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
    assert!(
        !ids(&s).contains(&"7.000001".to_string()),
        "never unsent ones"
    );
}

#[test]
fn held_unread_counts_others_delivered_messages_after_last_read() {
    let mut c = unread("C1", "x", "4.000001", 0, false);
    c.last_read = Some(ts("1.000001"));
    let (_, mut s) = ws("a", vec![c, unread("C2", "y", "1.000001", 0, false)]);
    reduce(&mut s, Input::Open(cid("C1")));
    history(&mut s, &[], false);
    for (t, author) in [
        ("1.000001", "other"),
        ("2.000001", "other"),
        ("3.000001", "me"),
        ("4.000001", "other"),
    ] {
        let mut m = msg("C1", t, "x");
        m.author = Some(uid(author));
        reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    }
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
    let h = held_unread(&s, &cid("C1")).expect("held");
    assert_eq!((h.count, h.partial), (2, false));
    assert_eq!(held_unread(&s, &cid("C2")), None, "no held window");
    // History older than the held rows may hold more unread ones.
    s.windows
        .get_mut(&cid("C1"))
        .unwrap()
        .set_has_more_after(true);
    assert!(held_unread(&s, &cid("C1")).unwrap().partial);
}

/// C1 read at 1, holding 2: then a reconnect, with 3 and 4 posted while away.
fn reconnected() -> WorkspaceState {
    let mut c = unread("C1", "x", "2.000001", 0, false);
    c.last_read = Some(ts("1.000001"));
    let (_, mut s) = ws("a", vec![c]);
    reduce(&mut s, Input::Open(cid("C1")));
    history(&mut s, &[], false);
    post(&mut s, "2.000001");
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    s
}
/// A history page of C1 with posts by someone else at `times`.
fn history(s: &mut WorkspaceState, times: &[&str], has_more: bool) -> Vec<Effect> {
    let page = HistoryPage {
        messages: times.iter().map(|t| theirs(t)).collect(),
        has_more,
        thread_read: None,
    };
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page,
        },
    )
}
/// The timestamps C1's window holds, oldest first.
fn rows(s: &WorkspaceState) -> Vec<&str> {
    let w = &s.windows[&cid("C1")];
    w.messages().iter().map(|m| &*m.id.ts.0).collect()
}
fn gaps(fx: &[Effect]) -> Vec<Gap> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(PersistOp::AddGap(g)) => Some(g.clone()),
            _ => None,
        })
        .collect()
}
fn theirs(t: &str) -> Message {
    let mut m = msg("C1", t, "x");
    m.author = Some(uid("other"));
    m
}
fn post(s: &mut WorkspaceState, t: &str) {
    let mut m = msg("C1", t, "x");
    m.author = Some(uid("other"));
    reduce(s, Input::Provider(ProviderEvent::MessagePosted(m)));
}
fn counts(s: &mut WorkspaceState, latest: &str) {
    reduce(
        s,
        Input::CountsLoaded(vec![ConversationCounts {
            conversation: cid("C1"),
            latest: Some(ts(latest)),
            last_read: Some(ts("1.000001")),
            unread: true,
            mentions: 0,
            thread_mentions: 0,
        }]),
    );
}
fn caught_up(s: &mut WorkspaceState, times: &[&str]) {
    let messages = times
        .iter()
        .map(|t| {
            let mut m = msg("C1", t, "x");
            m.author = Some(uid("other"));
            m
        })
        .collect();
    reduce(
        s,
        Input::CaughtUp(CatchUpResult {
            conversation: cid("C1"),
            after: ts("2.000001"),
            messages,
            gap: None,
        }),
    );
}
fn held(s: &WorkspaceState) -> (u32, bool) {
    let h = held_unread(s, &cid("C1")).expect("held");
    (h.count, h.partial)
}

#[test]
fn held_unread_is_partial_while_latest_is_newer_than_the_held_messages() {
    let mut s = reconnected();
    counts(&mut s, "4.000001");
    assert_eq!(held(&s), (1, true));
    caught_up(&mut s, &["3.000001", "4.000001"]);
    assert_eq!(held(&s), (3, false));
}

/// The live post makes the newest held message the latest one, hiding the
/// hole before it.
#[test]
fn held_unread_is_partial_when_a_live_post_lands_before_the_catch_up() {
    let mut s = reconnected();
    post(&mut s, "5.000001");
    assert_eq!(held(&s), (2, true));
    counts(&mut s, "5.000001");
    assert_eq!(held(&s), (2, true));
    caught_up(&mut s, &["3.000001", "4.000001", "5.000001"]);
    assert_eq!(held(&s), (4, false));
}

#[test]
fn held_unread_is_exact_when_nothing_was_missed() {
    let mut s = reconnected();
    counts(&mut s, "2.000001");
    assert_eq!(held(&s), (1, false));
    post(&mut s, "5.000001");
    assert_eq!(held(&s), (2, false));
}

/// The newest held row is the newest known one, but nobody has said yet that
/// nothing was posted while away (a counts request still out, or failed).
#[test]
fn held_unread_is_partial_before_any_counts_answer() {
    let s = reconnected();
    assert_eq!(held(&s), (1, true));
}

#[test]
fn outdated_answers_keep_held_unread_partial() {
    let mut s = reconnected();
    reduce(
        &mut s,
        Input::OutdatedCounts(vec![ConversationCounts {
            conversation: cid("C1"),
            latest: Some(ts("2.000001")),
            last_read: Some(ts("1.000001")),
            unread: true,
            mentions: 0,
            thread_mentions: 0,
        }]),
    );
    assert_eq!(held(&s), (1, true));
    reduce(
        &mut s,
        Input::OutdatedCaughtUp(CatchUpResult {
            conversation: cid("C1"),
            after: ts("2.000001"),
            messages: Vec::new(),
            gap: None,
        }),
    );
    assert_eq!(held(&s), (1, true));
}

/// C1 known to be read at 1 with its latest message at 2, nothing held.
fn untouched() -> WorkspaceState {
    let mut c = unread("C1", "x", "2.000001", 0, false);
    c.last_read = Some(ts("1.000001"));
    ws("a", vec![c]).1
}
/// The read marker back at 1: opening and loading mark the conversation read.
fn read_at_one(s: &mut WorkspaceState) {
    if let Some(c) = s.conversations.get_mut(&cid("C1")) {
        c.last_read = Some(ts("1.000001"));
    }
}
/// Opened, with the page holding 2 and nothing older.
fn loaded(times: &[&str], has_more: bool) -> WorkspaceState {
    let mut s = untouched();
    reduce(&mut s, Input::Open(cid("C1")));
    history(&mut s, times, has_more);
    read_at_one(&mut s);
    s
}
/// Painted from the store (rows 1 and 2), no history page yet.
fn cached() -> WorkspaceState {
    let mut s = untouched();
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("C1")),
            messages: vec![theirs("1.000001"), theirs("2.000001")],
        },
    );
    s
}

/// A send makes a window for a conversation whose history was never fetched.
#[test]
fn held_unread_is_partial_after_a_send_to_a_conversation_never_opened() {
    let mut s = untouched();
    let now: MessageTs = ts("3.000001");
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("C1"),
            text: Arc::from("hi"),
            thread: None,
            id: ClientMsgId(Arc::from("a")),
            now: now.clone(),
            now_ms: 3000,
        },
    );
    let mut mine = msg("C1", "3.000001", "hi");
    mine.author = Some(uid("me"));
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("C1"),
            id: ClientMsgId(Arc::from("a")),
            result: Ok(mine),
        },
    );
    read_at_one(&mut s);
    post(&mut s, "4.000001");
    assert_eq!(held(&s), (1, true));
}

#[test]
fn held_unread_is_exact_only_when_every_condition_is_proven() {
    assert_eq!(held(&loaded(&["2.000001"], false)), (1, false), "loaded");
    assert_eq!(
        held(&loaded(&["1.000001", "2.000001"], true)),
        (1, false),
        "older history exists, held from the read marker"
    );

    let mut never = untouched();
    reduce(&mut never, Input::Open(cid("C1")));
    post(&mut never, "2.000001");
    read_at_one(&mut never);
    let older_unread = loaded(&["2.000001"], true);
    let mut detached = loaded(&["2.000001"], false);
    detached
        .windows
        .get_mut(&cid("C1"))
        .unwrap()
        .set_has_more_after(true);
    let mut painted = cached();
    reduce(&mut painted, Input::KeptPainted(cid("C1")));
    counts(&mut painted, "2.000001");
    let mut missed = loaded(&["2.000001"], false);
    reduce(&mut missed, Input::Provider(ProviderEvent::Disconnected));
    reduce(
        &mut missed,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    let mut behind = loaded(&["2.000001"], false);
    counts(&mut behind, "3.000001");
    let mut latest_unknown = loaded(&["2.000001"], false);
    if let Some(c) = latest_unknown.conversations.get_mut(&cid("C1")) {
        c.latest = None;
    }
    for (name, s) in [
        ("history never loaded", never),
        ("older unread rows not held", older_unread),
        ("detached from the newest end", detached),
        ("painted and not reconciled", painted),
        ("may have missed a message", missed),
        ("latest not held", behind),
        ("latest unknown", latest_unknown),
    ] {
        assert!(held(&s).1, "{name}");
    }
}

/// The store's rows may stop short of what was posted since: a live post
/// would otherwise look like the only message after them.
#[test]
fn held_unread_is_partial_on_stored_rows_until_counts_say_nothing_is_newer() {
    let mut s = cached();
    assert_eq!(held(&s), (1, true));
    counts(&mut s, "2.000001");
    assert_eq!(held(&s), (1, false));
}

#[test]
fn held_unread_is_exact_for_an_opened_conversation_with_new_live_posts() {
    let mut s = loaded(&["2.000001"], false);
    post(&mut s, "3.000001");
    post(&mut s, "4.000001");
    assert_eq!(held(&s), (3, false));
}

/// Stored rows painted again (after a jump to the latest or a wake) are
/// confirmed by the newest page that reaches them.
#[test]
fn held_unread_is_exact_once_the_newest_page_reaches_the_stored_rows() {
    let mut s = cached();
    history(&mut s, &["1.000001", "2.000001"], true);
    read_at_one(&mut s);
    post(&mut s, "3.000001");
    assert_eq!(held(&s), (2, false));
}

#[test]
fn held_unread_is_exact_once_a_newest_page_has_nothing_older_than_stored_rows() {
    let mut s = cached();
    history(&mut s, &["5.000001"], false);
    read_at_one(&mut s);
    assert_eq!(held(&s), (2, false));
}

/// Rows may be missing between the stored ones and the page.
#[test]
fn held_unread_stays_partial_when_the_newest_page_starts_above_the_stored_rows() {
    let mut s = cached();
    history(&mut s, &["5.000001"], true);
    read_at_one(&mut s);
    assert_eq!(held(&s), (1, true));
}

/// Joined to the stored rows, the page would hide what is missing between
/// them, on screen and in the store.
#[test]
fn a_newest_page_above_the_stored_rows_records_the_gap_and_drops_them() {
    let mut s = cached();
    let fx = history(&mut s, &["5.000001", "6.000001"], true);
    assert_eq!(
        gaps(&fx),
        [Gap {
            conversation: cid("C1"),
            after: ts("2.000001"),
            before: ts("5.000001"),
        }]
    );
    assert_eq!(rows(&s), ["5.000001", "6.000001"]);
    assert!(s.windows[&cid("C1")].has_more_before());
}

#[test]
fn a_newest_page_that_reaches_the_stored_rows_or_the_start_keeps_them() {
    for (name, page, has_more, all) in [
        (
            "reaches the newest stored row",
            ["2.000001", "3.000001"],
            true,
            ["1.000001", "2.000001", "3.000001"].as_slice(),
        ),
        (
            "nothing older than the page",
            ["5.000001", "6.000001"],
            false,
            ["1.000001", "2.000001", "5.000001", "6.000001"].as_slice(),
        ),
    ] {
        let mut s = cached();
        let fx = history(&mut s, &page, has_more);
        assert!(gaps(&fx).is_empty(), "{name}");
        assert_eq!(rows(&s), all, "{name}");
    }
}

#[test]
fn sends_not_delivered_stay_when_the_page_replaces_the_stored_rows() {
    let mut s = cached();
    for (id, at) in [("failed", "7.000001"), ("pending", "8.000001")] {
        reduce(
            &mut s,
            Input::Send {
                conversation: cid("C1"),
                text: Arc::from("hi"),
                thread: None,
                id: ClientMsgId(Arc::from(id)),
                now: ts(at),
                now_ms: 7000,
            },
        );
    }
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("C1"),
            id: ClientMsgId(Arc::from("failed")),
            result: Err(ProviderError::Other("no".into())),
        },
    );
    history(&mut s, &["5.000001", "6.000001"], true);
    let kept: Vec<_> = s.windows[&cid("C1")]
        .messages()
        .iter()
        .map(|m| m.client_msg_id.as_ref().map(|c| &*c.0))
        .collect();
    assert_eq!(kept, [None, None, Some("failed"), Some("pending")]);
}

/// The page may have been asked for before the reconnect.
#[test]
fn held_unread_keeps_the_reconnect_mark_after_a_newest_page() {
    let reconnect = |s: &mut WorkspaceState| {
        reduce(s, Input::Provider(ProviderEvent::Disconnected));
        reduce(
            s,
            Input::Provider(ProviderEvent::Connected { reconnect: true }),
        );
    };
    for (name, mut s) in [
        ("loaded", loaded(&["2.000001"], false)),
        ("painted from the store", cached()),
    ] {
        reconnect(&mut s);
        history(&mut s, &["1.000001", "2.000001"], false);
        read_at_one(&mut s);
        assert!(held(&s).1, "{name}");
    }
}
