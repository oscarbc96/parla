use std::sync::Arc;

use domain::test_support::{cid, conv, msg, ts, uid};
use domain::{
    Bootstrap, Broadcast, ConversationCounts, ConversationKind, Effect, HistoryPage, Input, Load,
    Loaded, Mention, Message, NotifyLevel, ProviderEvent, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state_with(convs: Vec<domain::Conversation>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: convs,
            members: vec![],
        }),
    );
    s
}
fn post(s: &mut WorkspaceState, m: Message) -> Vec<Effect> {
    reduce(s, Input::Provider(ProviderEvent::MessagePosted(m)))
}
fn mentioning(mut m: Message, x: Mention) -> Message {
    m.mentions = Arc::from([x]);
    m
}
fn mark_reads(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::MarkRead { ts, .. } => Some(ts.0.to_string()),
            _ => None,
        })
        .collect()
}
fn focus(s: &mut WorkspaceState, c: Option<&str>, bottom: bool, active: bool) -> Vec<Effect> {
    reduce(
        s,
        Input::Focus {
            conversation: c.map(cid),
            at_bottom: bottom,
            window_active: active,
        },
    )
}

#[test]
fn counts_loaded_sets_state() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(
        &mut s,
        Input::CountsLoaded(vec![ConversationCounts {
            conversation: cid("c1"),
            latest: Some(ts("9.000000")),
            last_read: Some(ts("5.000000")),
            unread: true,
            mentions: 2,
            thread_mentions: 0,
        }]),
    );
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 2);
    assert_eq!(c.last_read, Some(ts("5.000000")));
    assert_eq!(c.latest, Some(ts("9.000000")));
}

#[test]
fn own_message_never_unread() {
    let mut s = state_with(vec![conv("c1", "g")]);
    let mut m = msg("c1", "5.000000", "hi");
    m.author = Some(uid("me"));
    post(&mut s, mentioning(m, Mention::User(uid("me"))));
    let c = &s.conversations[&cid("c1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
}

#[test]
fn dm_message_counts_as_mention() {
    let mut d = conv("d1", "ann");
    d.kind = ConversationKind::Direct;
    let mut s = state_with(vec![d]);
    post(&mut s, msg("d1", "5.000000", "yo"));
    let c = &s.conversations[&cid("d1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
}

#[test]
fn self_mention_counts_broadcast_in_muted_does_not() {
    let mut muted = conv("c1", "g");
    muted.is_muted = true;
    let mut s = state_with(vec![muted]);
    post(
        &mut s,
        mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Broadcast(Broadcast::Channel),
        ),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 0);
    post(
        &mut s,
        mentioning(msg("c1", "6.000000", "b"), Mention::User(uid("me"))),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 1);

    let mut s = state_with(vec![conv("c2", "h")]);
    post(
        &mut s,
        mentioning(
            msg("c2", "5.000000", "a"),
            Mention::Broadcast(Broadcast::Here),
        ),
    );
    assert_eq!(s.conversations[&cid("c2")].mentions, 1);
}

#[test]
fn focused_at_bottom_marks_read_once() {
    let mut s = state_with(vec![conv("c1", "g")]);
    focus(&mut s, Some("c1"), true, true);
    let fx = post(&mut s, msg("c1", "5.000000", "a"));
    assert_eq!(mark_reads(&fx), vec!["5.000000"]);
    let fx = focus(&mut s, Some("c1"), true, true);
    assert!(mark_reads(&fx).is_empty());
    assert!(!s.conversations[&cid("c1")].unread);
}

#[test]
fn inactive_window_does_not_mark_read() {
    let mut s = state_with(vec![conv("c1", "g")]);
    focus(&mut s, Some("c1"), true, false);
    let fx = post(&mut s, msg("c1", "5.000000", "a"));
    assert!(mark_reads(&fx).is_empty());
    assert!(s.conversations[&cid("c1")].unread);
    let fx = focus(&mut s, Some("c1"), false, true);
    assert!(mark_reads(&fx).is_empty());
    let fx = focus(&mut s, Some("c1"), true, true);
    assert_eq!(mark_reads(&fx), vec!["5.000000"]);
}

#[test]
fn mark_unread_sets_marker_before_message_and_sticks() {
    let mut s = state_with(vec![conv("c1", "g"), conv("c2", "h")]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.000000", "a"), msg("c1", "2.000000", "b")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    focus(&mut s, Some("c1"), true, true);
    let fx = reduce(
        &mut s,
        Input::MarkUnread(domain::test_support::mid("c1", "2.000000")),
    );
    assert_eq!(mark_reads(&fx), vec!["1.000000"]);
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.last_read, Some(ts("1.000000")));
    // sticky
    let fx = focus(&mut s, Some("c1"), true, true);
    assert!(mark_reads(&fx).is_empty());
    focus(&mut s, Some("c2"), true, true);
    let fx = focus(&mut s, Some("c1"), true, true);
    assert_eq!(mark_reads(&fx), vec!["2.000000"]);

    // first message: falls back to just_before
    reduce(
        &mut s,
        Input::MarkUnread(domain::test_support::mid("c1", "1.000000")),
    );
    assert_eq!(s.conversations[&cid("c1")].last_read, Some(ts("0.999999")));
}

#[test]
fn read_marker_from_other_device_clears() {
    let mut d = conv("d1", "ann");
    d.kind = ConversationKind::Direct;
    let mut s = state_with(vec![d]);
    for t in ["1.000000", "2.000000", "3.000000"] {
        reduce(
            &mut s,
            Input::HistoryLoaded {
                conversation: cid("d1"),
                page: HistoryPage {
                    messages: vec![msg("d1", t, "x")],
                    has_more: false,
                    thread_read: None,
                },
            },
        );
        post(&mut s, msg("d1", t, "x"));
    }
    assert_eq!(s.conversations[&cid("d1")].mentions, 3);
    let marker = |t: &str| {
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid("d1"),
            ts: ts(t),
        })
    };
    reduce(&mut s, marker("1.000000"));
    let c = &s.conversations[&cid("d1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 2);
    reduce(&mut s, marker("3.000000"));
    let c = &s.conversations[&cid("d1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
}

#[test]
fn totals_exclude_muted_unread() {
    let mut muted = conv("c2", "m");
    muted.is_muted = true;
    let mut s = state_with(vec![conv("c1", "g"), muted]);
    post(&mut s, msg("c1", "5.000000", "a"));
    post(&mut s, msg("c2", "5.000000", "a"));
    post(
        &mut s,
        mentioning(msg("c2", "6.000000", "a"), Mention::User(uid("me"))),
    );
    let t = s.totals();
    assert_eq!(t.conversations, 1);
    assert_eq!(t.mentions, 1);
}

fn read_markers(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(domain::PersistOp::ReadMarker { ts, .. }) => Some(ts.0.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn auto_mark_read_persists_the_marker() {
    let mut s = state_with(vec![conv("c1", "g")]);
    focus(&mut s, Some("c1"), true, true);
    let fx = post(&mut s, msg("c1", "5.000000", "a"));
    assert_eq!(mark_reads(&fx), vec!["5.000000"]);
    assert_eq!(read_markers(&fx), vec!["5.000000"]);
}

#[test]
fn open_persists_the_marker() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "2.000000", "b")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(mark_reads(&fx), vec!["2.000000"]);
    assert_eq!(read_markers(&fx), vec!["2.000000"]);
}

#[test]
fn opening_a_conversation_clears_its_badge_and_focus_marks_once() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(
        &mut s,
        mentioning(msg("c1", "5.000000", "hi"), Mention::User(uid("me"))),
    );
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread && c.mentions == 1);
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(mark_reads(&fx), ["5.000000"]);
    let c = &s.conversations[&cid("c1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
    assert_eq!(c.last_read, Some(ts("5.000000")));
    let fx = focus(&mut s, Some("c1"), true, true);
    assert!(
        mark_reads(&fx).is_empty(),
        "focus must not mark a second time"
    );
}

#[test]
fn a_stale_counts_snapshot_never_moves_the_markers_back() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(
        &mut s,
        mentioning(msg("c1", "9.000000", "hi"), Mention::User(uid("me"))),
    );
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(
        &mut s,
        Input::CountsLoaded(vec![ConversationCounts {
            conversation: cid("c1"),
            latest: Some(ts("5.000000")),
            last_read: Some(ts("3.000000")),
            unread: true,
            mentions: 4,
            thread_mentions: 0,
        }]),
    );
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.latest, Some(ts("9.000000")));
    assert_eq!(c.last_read, Some(ts("9.000000")));
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
}

/// Marking unread persists the whole unread state (flag, mentions, latest and
/// marker), not only the marker: the stored row is what the sidebar paints
/// from after a restart, before the provider's counts arrive.
#[test]
fn mark_unread_persists_the_unread_state() {
    let mut dm = conv("d1", "dm");
    dm.kind = ConversationKind::Direct;
    let mut s = state_with(vec![dm]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("d1"),
            page: HistoryPage {
                messages: vec![msg("d1", "1.000000", "a"), msg("d1", "2.000000", "b")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    focus(&mut s, Some("d1"), true, true);
    assert!(!s.conversations[&cid("d1")].unread);
    // The stored `latest` can trail the marked message.
    s.conversations.get_mut(&cid("d1")).unwrap().latest = Some(ts("1.000000"));
    let fx = reduce(
        &mut s,
        Input::MarkUnread(domain::test_support::mid("d1", "2.000000")),
    );
    let stored: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Persist(domain::PersistOp::Conversations(cs)) => Some(cs.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(stored.len(), 1, "one row, the marked conversation");
    let c = &stored[0];
    assert_eq!(c.id, cid("d1"));
    assert!(c.unread);
    assert_eq!(c.mentions, s.conversations[&cid("d1")].mentions);
    assert_eq!(c.mentions, 1, "an unread DM message counts as a mention");
    assert_eq!(c.last_read, Some(ts("1.000000")));
    assert_eq!(c.latest, Some(ts("2.000000")));
}

/// A failed row held at the bottom carries an older local ts: it is never
/// the message the marker moves back to.
#[test]
fn mark_unread_skips_unconfirmed_rows() {
    let mut s = state_with(vec![conv("c1", "g")]);
    s.self_user = Some(uid("me"));
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "10.000000", "a"), msg("c1", "20.000000", "b")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("c1"),
            text: Arc::from("queued"),
            thread: None,
            id: domain::test_support::cmid("q"),
            now: ts("5.000000"),
            now_ms: 5_000,
        },
    );
    let last = s.windows[&cid("c1")].messages().last().unwrap().clone();
    assert_eq!(&*last.text, "queued", "the local row is held at the bottom");
    reduce(
        &mut s,
        Input::MarkUnread(domain::test_support::mid("c1", "20.000000")),
    );
    assert_eq!(s.conversations[&cid("c1")].last_read, Some(ts("10.000000")));
}

/// A conversation that was never opened: only the provider's counts are known.
fn unopened_with_three_mentions() -> WorkspaceState {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(
        &mut s,
        Input::CountsLoaded(vec![ConversationCounts {
            conversation: cid("c1"),
            latest: Some(ts("10.000000")),
            last_read: Some(ts("2.000000")),
            unread: true,
            mentions: 3,
            thread_mentions: 0,
        }]),
    );
    assert!(!s.windows.contains_key(&cid("c1")));
    s
}
fn read_elsewhere(s: &mut WorkspaceState, t: &str) -> Vec<Effect> {
    reduce(
        s,
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid("c1"),
            ts: ts(t),
        }),
    )
}

#[test]
fn marker_below_latest_keeps_mentions_of_an_unopened_conversation() {
    let mut s = unopened_with_three_mentions();
    read_elsewhere(&mut s, "5.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.last_read, Some(ts("5.000000")));
    assert!(c.mentions > 0, "mentions dropped to {}", c.mentions);
    assert!(c.mentions <= 3);
}

#[test]
fn marker_at_latest_clears_mentions_of_an_unopened_conversation() {
    let mut s = unopened_with_three_mentions();
    read_elsewhere(&mut s, "10.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
}

/// c1 held in a live window, read up to 2.000000, and not focused.
fn open_but_unfocused() -> WorkspaceState {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "2.000000", "b")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(&mut s, Input::Open(cid("c1")));
    focus(&mut s, None, false, true);
    assert_eq!(s.conversations[&cid("c1")].last_read, Some(ts("2.000000")));
    s
}
fn delete(s: &mut WorkspaceState, c: &str, t: &str) -> Vec<Effect> {
    let id = msg(c, t, "").id;
    reduce(s, Input::Provider(ProviderEvent::MessageDeleted(id)))
}

#[test]
fn deleting_an_unread_mention_clears_the_badge_and_latest() {
    let mut s = open_but_unfocused();
    post(
        &mut s,
        mentioning(msg("c1", "5.000000", "hi"), Mention::User(uid("me"))),
    );
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
    assert_eq!(c.latest, Some(ts("5.000000")));

    let fx = delete(&mut s, "c1", "5.000000");
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.mentions, 0);
    assert!(!c.unread);
    assert_eq!(c.latest, Some(ts("2.000000")));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(domain::Changed::Conversations))),
        "the sidebar must redraw"
    );
}

#[test]
fn deleting_one_unread_message_keeps_the_other_mention() {
    let mut s = open_but_unfocused();
    post(
        &mut s,
        mentioning(msg("c1", "5.000000", "hi"), Mention::User(uid("me"))),
    );
    post(&mut s, msg("c1", "6.000000", "plain"));
    delete(&mut s, "c1", "6.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
    assert_eq!(c.latest, Some(ts("5.000000")));
}

#[test]
fn deleting_a_read_message_leaves_the_counts() {
    let mut s = open_but_unfocused();
    post(
        &mut s,
        mentioning(msg("c1", "5.000000", "hi"), Mention::User(uid("me"))),
    );
    delete(&mut s, "c1", "2.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
    assert_eq!(c.latest, Some(ts("5.000000")));
}

#[test]
fn deleting_a_mention_outside_any_window_leaves_the_counts() {
    // Without the message there is no telling whether it was a mention.
    let mut s = state_with(vec![conv("c1", "g")]);
    post(
        &mut s,
        mentioning(msg("c1", "5.000000", "hi"), Mention::User(uid("me"))),
    );
    post(&mut s, msg("c1", "6.000000", "plain"));
    delete(&mut s, "c1", "6.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
}

/// The conversation rows a reduce asked the store to upsert.
fn stored_rows(fx: &[Effect]) -> Vec<domain::Conversation> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(domain::PersistOp::Conversations(v)) => Some(v.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn read_up_to(t: &str) -> domain::Conversation {
    let mut c = conv("c1", "g");
    c.last_read = Some(ts(t));
    c.latest = Some(ts(t));
    c
}

#[test]
fn a_live_post_that_turns_a_conversation_unread_stores_its_row() {
    // The stored row paints the sidebar after a restart: it has to learn that
    // the conversation went unread, and where its newest message now is.
    let mut s = state_with(vec![read_up_to("4.000000")]);
    let rows = stored_rows(&post(&mut s, msg("c1", "5.000000", "a")));
    assert_eq!(rows.len(), 1);
    assert!(rows[0].unread);
    assert_eq!(rows[0].mentions, 0);
    assert_eq!(rows[0].latest, Some(ts("5.000000")));
    assert_eq!(rows[0].last_read, Some(ts("4.000000")));
}

#[test]
fn more_posts_in_an_unread_conversation_store_the_row_only_for_a_mention() {
    // Live posts are a hot path: chatter in a conversation already stored as
    // unread writes no row; a mention changes the badge, so it does.
    let mut s = state_with(vec![read_up_to("4.000000")]);
    post(&mut s, msg("c1", "5.000000", "a"));
    assert!(stored_rows(&post(&mut s, msg("c1", "6.000000", "b"))).is_empty());
    let rows = stored_rows(&post(
        &mut s,
        mentioning(msg("c1", "7.000000", "c"), Mention::User(uid("me"))),
    ));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].mentions, 1);
    assert_eq!(rows[0].latest, Some(ts("7.000000")));
}

#[test]
fn a_live_post_read_on_arrival_or_written_by_the_user_stores_no_row() {
    let mut s = state_with(vec![read_up_to("4.000000")]);
    let mut own = msg("c1", "5.000000", "mine");
    own.author = Some(uid("me"));
    assert!(stored_rows(&post(&mut s, own)).is_empty());
    // Viewed at the bottom: the read marker alone keeps the stored row read.
    focus(&mut s, Some("c1"), true, true);
    let fx = post(&mut s, msg("c1", "6.000000", "a"));
    assert_eq!(mark_reads(&fx), vec!["6.000000"]);
    assert!(stored_rows(&fx).is_empty());
}

#[test]
fn a_marker_short_of_the_newest_live_post_stores_the_row() {
    // The stored `latest` trails posts that wrote no row. A marker that
    // reaches it but not the newest post would store the conversation as read.
    let mut s = state_with(vec![read_up_to("4.000000")]);
    post(&mut s, msg("c1", "5.000000", "a"));
    post(&mut s, msg("c1", "6.000000", "b"));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid("c1"),
            ts: ts("5.000000"),
        }),
    );
    let rows = stored_rows(&fx);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].unread);
    assert_eq!(rows[0].last_read, Some(ts("5.000000")));
    assert_eq!(rows[0].latest, Some(ts("6.000000")));
    // A marker that reads everything needs no row: the marker clears it.
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid("c1"),
            ts: ts("6.000000"),
        }),
    );
    assert!(stored_rows(&fx).is_empty());
    assert!(!s.conversations[&cid("c1")].unread);
}

fn lookups(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Load(Load::Conversation(_))))
        .count()
}

#[test]
fn a_post_to_an_unknown_conversation_looks_it_up_once_and_badges_it_on_arrival() {
    let mut s = state_with(vec![conv("c1", "g")]);
    s.caps.conversation_lookup = true;
    let mut m1 = msg("d9", "5.000000", "hi");
    m1.author = Some(uid("other"));
    let mut m2 = msg("d9", "6.000000", "again");
    m2.author = Some(uid("other"));
    assert_eq!(lookups(&post(&mut s, m1)), 1);
    assert_eq!(lookups(&post(&mut s, m2)), 0);
    assert!(!s.conversations.contains_key(&cid("d9")));

    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Conversation(conv("d9", "dm")))),
    );
    let c = &s.conversations[&cid("d9")];
    assert!(c.unread);
    assert!(s.totals().conversations >= 1);
}

#[test]
fn counts_for_an_unknown_conversation_look_it_up_and_apply_on_arrival() {
    let mut s = state_with(vec![conv("c1", "g")]);
    s.caps.conversation_lookup = true;
    let fx = reduce(
        &mut s,
        Input::CountsLoaded(vec![ConversationCounts {
            conversation: cid("d8"),
            latest: Some(ts("9.000000")),
            last_read: Some(ts("5.000000")),
            unread: true,
            mentions: 2,
            thread_mentions: 0,
        }]),
    );
    assert_eq!(lookups(&fx), 1);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Conversation(conv("d8", "dm")))),
    );
    let c = &s.conversations[&cid("d8")];
    assert!(c.unread);
    assert_eq!(c.mentions, 2);
}

fn local_mute(s: &mut WorkspaceState, c: &str, muted: bool) {
    reduce(
        s,
        Input::SetLocalNotifyPrefs {
            conversation: cid(c),
            prefs: domain::ConversationPrefs {
                level: NotifyLevel::All,
                muted,
            },
        },
    );
}

#[test]
fn a_parla_mute_stops_broadcast_mentions_counting() {
    let mut s = state_with(vec![conv("c1", "g")]);
    assert!(!s.caps.notify_prefs);
    local_mute(&mut s, "c1", true);
    post(
        &mut s,
        mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Broadcast(Broadcast::Channel),
        ),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 0);
    assert_eq!(s.totals().mentions, 0);
    // A direct mention still counts.
    post(
        &mut s,
        mentioning(msg("c1", "6.000000", "b"), Mention::User(uid("me"))),
    );
    assert_eq!(s.totals().mentions, 1);
}

#[test]
fn unmuting_in_parla_a_provider_muted_conversation_counts_broadcasts() {
    let mut c = conv("c1", "g");
    c.is_muted = true;
    let mut s = state_with(vec![c]);
    local_mute(&mut s, "c1", false);
    post(
        &mut s,
        mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Broadcast(Broadcast::Channel),
        ),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 1);
    assert_eq!(s.totals().mentions, 1);
}

#[test]
fn a_parla_mute_does_not_count_the_conversation_as_unread_in_totals() {
    let mut s = state_with(vec![conv("c1", "g")]);
    local_mute(&mut s, "c1", true);
    post(&mut s, msg("c1", "5.000000", "a"));
    assert!(s.conversations[&cid("c1")].unread);
    assert_eq!(s.totals().conversations, 0);
}

#[test]
fn muting_in_parla_recounts_the_mentions_already_held() {
    let mut s = open_but_unfocused();
    post(
        &mut s,
        mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Broadcast(Broadcast::Channel),
        ),
    );
    assert_eq!(s.totals().mentions, 1);
    local_mute(&mut s, "c1", true);
    assert_eq!(s.totals().mentions, 0);
    local_mute(&mut s, "c1", false);
    assert_eq!(s.totals().mentions, 1);
}

fn counts(
    c: &str,
    last_read: &str,
    latest: &str,
    unread: bool,
    mentions: u32,
) -> ConversationCounts {
    ConversationCounts {
        conversation: cid(c),
        latest: Some(ts(latest)),
        last_read: Some(ts(last_read)),
        unread,
        mentions,
        thread_mentions: 0,
    }
}

fn thread_counts(pairs: &[(&str, u32)]) -> Input {
    Input::Provider(ProviderEvent::ThreadMentionCounts(
        pairs.iter().map(|(c, n)| (cid(c), *n)).collect(),
    ))
}

#[test]
fn counts_carry_thread_mentions_into_the_badge_and_totals() {
    let mut s = state_with(vec![conv("c1", "g"), conv("c2", "h")]);
    let mut k = counts("c1", "5.000000", "5.000000", false, 0);
    k.thread_mentions = 2;
    reduce(&mut s, Input::CountsLoaded(vec![k]));
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.thread_mentions, 2);
    assert!(!c.unread, "a thread mention never makes the row unread");
    assert_eq!(c.badge(), 2);
    assert_eq!(s.totals().mentions, 2);
    assert_eq!(s.totals().conversations, 0);
}

#[test]
fn a_stale_snapshot_still_updates_thread_mentions() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(&mut s, msg("c1", "9.000000", "hi"));
    reduce(&mut s, Input::Open(cid("c1")));
    let mut k = counts("c1", "3.000000", "5.000000", true, 4);
    k.thread_mentions = 1;
    reduce(&mut s, Input::CountsLoaded(vec![k]));
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.last_read, Some(ts("9.000000")), "the marker is kept");
    assert_eq!(c.thread_mentions, 1);
}

#[test]
fn reading_the_conversation_keeps_its_thread_mentions() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 1)]));
    post(
        &mut s,
        mentioning(msg("c1", "9.000000", "hi"), Mention::User(uid("me"))),
    );
    reduce(
        &mut s,
        Input::MarkRead {
            conversation: cid("c1"),
            ts: ts("9.000000"),
        },
    );
    let c = &s.conversations[&cid("c1")];
    assert_eq!((c.mentions, c.thread_mentions), (0, 1));
}

#[test]
fn live_thread_mention_counts_replace_the_whole_state_and_persist() {
    let mut s = state_with(vec![conv("c1", "g"), conv("c2", "h"), conv("c3", "k")]);
    reduce(&mut s, thread_counts(&[("c1", 2), ("c2", 1)]));
    assert_eq!(s.conversations[&cid("c1")].thread_mentions, 2);
    assert_eq!(s.conversations[&cid("c2")].thread_mentions, 1);
    let fx = reduce(&mut s, thread_counts(&[("c2", 3)]));
    assert_eq!(
        s.conversations[&cid("c1")].thread_mentions,
        0,
        "missing from the map: none left"
    );
    assert_eq!(s.conversations[&cid("c2")].thread_mentions, 3);
    let stored: Vec<(String, u32)> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Persist(domain::PersistOp::Conversations(cs)) => Some(cs.clone()),
            _ => None,
        })
        .flatten()
        .map(|c| (c.id.0.to_string(), c.thread_mentions))
        .collect();
    let mut stored = stored;
    stored.sort();
    assert_eq!(
        stored,
        vec![("c1".to_string(), 0), ("c2".to_string(), 3)],
        "only the changed rows are stored"
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(domain::Changed::Conversations)))
    );
    let fx = reduce(&mut s, thread_counts(&[("c2", 3)]));
    assert!(fx.is_empty(), "nothing changed, nothing to do: {fx:?}");
}

fn open_thread_with_mention(s: &mut WorkspaceState) {
    let root = domain::test_support::mid("c1", "1.000000");
    reduce(s, Input::OpenThread(root.clone()));
    let mut r = mentioning(msg("c1", "2.000000", "ping"), Mention::User(uid("me")));
    r.thread_root = Some(ts("1.000000"));
    let mut plain = msg("c1", "3.000000", "later");
    plain.thread_root = Some(ts("1.000000"));
    reduce(
        s,
        Input::RepliesLoaded {
            root,
            page: HistoryPage {
                messages: vec![msg("c1", "1.000000", "root"), r, plain],
                has_more: false,
                thread_read: None,
            },
        },
    );
}

#[test]
fn reading_a_thread_with_a_mention_brings_the_thread_badge_down_once() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    open_thread_with_mention(&mut s);
    assert_eq!(s.conversations[&cid("c1")].thread_mentions, 1);
    // The provider's echo of the same read must not count it twice.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ThreadReadMarker {
            root: domain::test_support::mid("c1", "1.000000"),
            ts: ts("3.000000"),
        }),
    );
    assert_eq!(s.conversations[&cid("c1")].thread_mentions, 1);
    // The provider's state wins on its next update.
    reduce(&mut s, thread_counts(&[]));
    assert_eq!(s.conversations[&cid("c1")].thread_mentions, 0);
}

/// Loads the first page of the thread at `root_ts`; `read` is the provider's
/// read cursor for it, when it sent one.
fn load_replies(
    s: &mut WorkspaceState,
    root_ts: &str,
    replies: &[(&str, bool)],
    read: Option<&str>,
) {
    let root = domain::test_support::mid("c1", root_ts);
    let mut messages = vec![msg("c1", root_ts, "root")];
    for (at, mention) in replies {
        let mut r = msg("c1", at, "reply");
        if *mention {
            r = mentioning(r, Mention::User(uid("me")));
        }
        r.thread_root = Some(ts(root_ts));
        messages.push(r);
    }
    reduce(
        s,
        Input::RepliesLoaded {
            root,
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: read.map(ts),
            },
        },
    );
}

fn thread_badge(s: &WorkspaceState) -> u32 {
    s.conversations[&cid("c1")].thread_mentions
}

fn reopen(s: &mut WorkspaceState) -> domain::MessageId {
    let root = domain::test_support::mid("c1", "1.000000");
    reduce(s, Input::CloseThread(root.clone()));
    reduce(s, Input::OpenThread(root.clone()));
    root
}

const REPLIES: &[(&str, bool)] = &[("2.000000", true), ("3.000000", false)];

#[test]
fn reopening_a_read_thread_with_the_providers_cursor_keeps_the_other_badge() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    open_thread_with_mention(&mut s);
    assert_eq!(thread_badge(&s), 1);
    reopen(&mut s);
    // The provider kept our mark: its cursor is at the newest reply.
    load_replies(&mut s, "1.000000", REPLIES, Some("3.000000"));
    assert_eq!(thread_badge(&s), 1, "the other thread's mention stays");
}

#[test]
fn reopening_before_the_provider_applied_our_mark_keeps_the_other_badge() {
    for cursor in [None, Some("1.000000")] {
        let mut s = state_with(vec![conv("c1", "g")]);
        reduce(&mut s, thread_counts(&[("c1", 2)]));
        open_thread_with_mention(&mut s);
        assert_eq!(thread_badge(&s), 1);
        // Closed and opened again while our mark is still on its way: the
        // provider's cursor and count are from before it.
        reopen(&mut s);
        load_replies(&mut s, "1.000000", REPLIES, cursor);
        assert_eq!(
            thread_badge(&s),
            1,
            "cursor {cursor:?}: the read mention leaves only once"
        );
    }
}

#[test]
fn the_first_open_after_a_restart_of_a_thread_read_elsewhere_keeps_the_badge() {
    let mut s = state_with(vec![conv("c1", "g")]);
    // The provider already counts the thread as read: one other mention left.
    reduce(&mut s, thread_counts(&[("c1", 1)]));
    let root = domain::test_support::mid("c1", "1.000000");
    reduce(&mut s, Input::OpenThread(root));
    load_replies(&mut s, "1.000000", REPLIES, Some("3.000000"));
    assert_eq!(thread_badge(&s), 1);
}

#[test]
fn a_mention_after_the_cursor_is_cleared_once_on_open() {
    let mut s = state_with(vec![conv("c1", "g")]);
    // Two threads' mentions: the old one read (cursor 3), a new one at 5.
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    let root = domain::test_support::mid("c1", "1.000000");
    reduce(&mut s, Input::OpenThread(root));
    load_replies(
        &mut s,
        "1.000000",
        &[("2.000000", true), ("3.000000", false), ("5.000000", true)],
        Some("3.000000"),
    );
    assert_eq!(
        thread_badge(&s),
        1,
        "only the mention after the cursor left"
    );
}

#[test]
fn without_a_cursor_the_local_marker_decides_as_before() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    let root = domain::test_support::mid("c1", "1.000000");
    reduce(&mut s, Input::OpenThread(root));
    load_replies(&mut s, "1.000000", REPLIES, None);
    assert_eq!(thread_badge(&s), 1, "the held mention leaves the badge");
}

#[test]
fn a_thread_marked_unread_elsewhere_counts_again_on_reopen() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    open_thread_with_mention(&mut s);
    assert_eq!(thread_badge(&s), 1);
    // Marked unread elsewhere: its cursor is before the mention and the
    // provider counts it again.
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    reopen(&mut s);
    load_replies(&mut s, "1.000000", REPLIES, Some("1.500000"));
    assert_eq!(thread_badge(&s), 1, "read again, so it leaves the badge");
}

#[test]
fn a_zero_or_malformed_cursor_counts_like_no_cursor() {
    for cursor in ["0000000000.000000", "garbage", ""] {
        let mut s = state_with(vec![conv("c1", "g")]);
        reduce(&mut s, thread_counts(&[("c1", 2)]));
        let root = domain::test_support::mid("c1", "1.000000");
        reduce(&mut s, Input::OpenThread(root));
        load_replies(&mut s, "1.000000", REPLIES, Some(cursor));
        assert_eq!(thread_badge(&s), 1, "cursor {cursor:?}: the mention leaves");
    }
}

#[test]
fn a_rejected_read_is_not_taken_as_read_on_reopen() {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    open_thread_with_mention(&mut s);
    // The mark never reached the provider: its cursor and count are as before.
    reduce(&mut s, thread_counts(&[("c1", 2)]));
    reopen(&mut s);
    load_replies(&mut s, "1.000000", REPLIES, Some("1.000000"));
    assert_eq!(thread_badge(&s), 1);
}

/// The server moved the marker back (marked unread elsewhere, or a local mark
/// that never reached it): with no mark of ours under way, its snapshot wins.
#[test]
fn a_snapshot_behind_the_local_marker_wins_when_no_mark_is_under_way() {
    let mut c = conv("c1", "g");
    c.last_read = Some(ts("9.000000"));
    c.latest = Some(ts("9.000000"));
    let mut s = state_with(vec![c]);
    reduce(
        &mut s,
        Input::CountsLoaded(vec![counts("c1", "5.000000", "9.000000", true, 1)]),
    );
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.last_read, Some(ts("5.000000")));
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
}

#[test]
fn a_snapshot_behind_a_mark_in_flight_is_ignored() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(&mut s, msg("c1", "9.000000", "hi"));
    let fx = reduce(
        &mut s,
        Input::MarkRead {
            conversation: cid("c1"),
            ts: ts("9.000000"),
        },
    );
    assert_eq!(mark_reads(&fx), vec!["9.000000"]);
    reduce(
        &mut s,
        Input::CountsLoaded(vec![counts("c1", "5.000000", "9.000000", true, 1)]),
    );
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.last_read, Some(ts("9.000000")));
    assert!(!c.unread);
}

#[test]
fn a_snapshot_behind_a_failed_mark_wins() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(&mut s, msg("c1", "9.000000", "hi"));
    reduce(
        &mut s,
        Input::MarkRead {
            conversation: cid("c1"),
            ts: ts("9.000000"),
        },
    );
    reduce(
        &mut s,
        Input::MarkReadSettled {
            conversation: cid("c1"),
            ok: false,
        },
    );
    reduce(
        &mut s,
        Input::CountsLoaded(vec![counts("c1", "5.000000", "9.000000", true, 0)]),
    );
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.last_read, Some(ts("5.000000")));
    assert!(
        c.unread,
        "the server never took the mark: still unread there"
    );
}

/// A snapshot asked for before a mark that then succeeded is older than it:
/// it is ignored once; the next one is the server's state again.
#[test]
fn a_confirmed_mark_outlives_one_older_snapshot_only() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(&mut s, msg("c1", "9.000000", "hi"));
    reduce(
        &mut s,
        Input::MarkRead {
            conversation: cid("c1"),
            ts: ts("9.000000"),
        },
    );
    reduce(
        &mut s,
        Input::MarkReadSettled {
            conversation: cid("c1"),
            ok: true,
        },
    );
    let stale = || Input::CountsLoaded(vec![counts("c1", "5.000000", "9.000000", true, 0)]);
    reduce(&mut s, stale());
    assert_eq!(s.conversations[&cid("c1")].last_read, Some(ts("9.000000")));
    // Marked unread elsewhere later: the next snapshot says so.
    reduce(&mut s, stale());
    assert_eq!(s.conversations[&cid("c1")].last_read, Some(ts("5.000000")));
}

/// Replying in a thread can move the conversation's marker past its newest
/// top-level message: that reads it.
#[test]
fn a_marker_past_latest_reads_the_conversation() {
    let mut s = unopened_with_three_mentions();
    read_elsewhere(&mut s, "12.000000");
    let c = &s.conversations[&cid("c1")];
    assert_eq!(c.last_read, Some(ts("12.000000")));
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
    assert_eq!(s.totals(), domain::UnreadTotals::default());
}

fn mine(c: &str, t: &str) -> Message {
    let mut m = msg(c, t, "mine");
    m.author = Some(uid("me"));
    m
}
fn marker(s: &mut WorkspaceState, c: &str, t: &str) -> Vec<Effect> {
    reduce(
        s,
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid(c),
            ts: ts(t),
        }),
    )
}
fn opened_at_bottom(newest: &str) -> WorkspaceState {
    let mut s = state_with(vec![conv("c1", "g")]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", newest, "theirs")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(&mut s, Input::Open(cid("c1")));
    focus(&mut s, Some("c1"), true, true);
    s
}

/// PAR-062: sending several messages in a row. Each send marks the
/// conversation read, and the provider echoes every mark back after the next
/// message: a marker short of our own newest message must not make the
/// conversation unread (it would jump to the Unreads section and back).
#[test]
fn own_messages_past_an_echoed_marker_stay_read() {
    let mut s = opened_at_bottom("2.000000");
    post(&mut s, mine("c1", "3.000000"));
    post(&mut s, mine("c1", "4.000000"));
    marker(&mut s, "c1", "3.000000");
    assert!(!s.conversations[&cid("c1")].unread, "echo of mark 3");
    post(&mut s, mine("c1", "5.000000"));
    marker(&mut s, "c1", "4.000000");
    assert!(!s.conversations[&cid("c1")].unread, "echo of mark 4");
    marker(&mut s, "c1", "5.000000");
    let c = &s.conversations[&cid("c1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
    assert_eq!(s.totals(), domain::UnreadTotals::default());
}

/// Looking elsewhere while the sends land: only someone else's message makes
/// the conversation unread, wherever the marker is.
#[test]
fn a_marker_behind_own_messages_reads_them_but_not_someone_elses() {
    let mut s = opened_at_bottom("2.000000");
    focus(&mut s, Some("c1"), true, false);
    post(&mut s, mine("c1", "3.000000"));
    post(&mut s, mine("c1", "4.000000"));
    marker(&mut s, "c1", "2.000000");
    assert!(!s.conversations[&cid("c1")].unread);
    post(&mut s, msg("c1", "5.000000", "theirs"));
    post(&mut s, mine("c1", "6.000000"));
    marker(&mut s, "c1", "4.000000");
    assert!(s.conversations[&cid("c1")].unread);
}

/// Without a live window that reaches the marker the messages after it are
/// not known: the conversation stays unread as before.
#[test]
fn a_marker_behind_unknown_messages_is_still_unread() {
    let mut s = state_with(vec![conv("c1", "g")]);
    post(&mut s, mine("c1", "4.000000"));
    marker(&mut s, "c1", "2.000000");
    assert!(s.conversations[&cid("c1")].unread);
}

/// Marking one's own message unread is the user's choice: it stays unread.
#[test]
fn marking_an_own_message_unread_keeps_it_unread() {
    let mut s = opened_at_bottom("2.000000");
    post(&mut s, mine("c1", "3.000000"));
    focus(&mut s, Some("c1"), false, true);
    reduce(
        &mut s,
        Input::MarkUnread(domain::test_support::mid("c1", "3.000000")),
    );
    assert!(s.conversations[&cid("c1")].unread);
}

/// The counts were asked for before a live post and answer after it: they
/// cannot say that post is read, unless their marker reaches it.
#[test]
fn a_snapshot_older_than_a_live_post_keeps_it_unread() {
    let mut d = conv("d1", "ann");
    d.kind = ConversationKind::Direct;
    let mut s = state_with(vec![d]);
    post(&mut s, msg("d1", "9.000000", "yo"));
    let mut k = counts("d1", "5.000000", "5.000000", false, 0);
    reduce(&mut s, Input::CountsLoaded(vec![k.clone()]));
    let c = &s.conversations[&cid("d1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 1);
    // Read elsewhere: the marker covers the post.
    k.last_read = Some(ts("9.000000"));
    reduce(&mut s, Input::CountsLoaded(vec![k]));
    let c = &s.conversations[&cid("d1")];
    assert!(!c.unread);
    assert_eq!(c.mentions, 0);
}

/// A bootstrap as the provider built it before any live post of these tests.
fn boot(s: &mut WorkspaceState, convs: Vec<domain::Conversation>) -> Vec<Effect> {
    reduce(
        s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: convs,
            members: vec![],
        }),
    )
}

/// Channel `c1`, read up to 5, with nothing newer.
fn read_to_five() -> domain::Conversation {
    let mut c = conv("c1", "general");
    c.last_read = Some(ts("5.000000"));
    c.latest = Some(ts("5.000000"));
    c
}

/// The row of `c1` the effects store last.
fn stored_row(fx: &[Effect]) -> domain::Conversation {
    fx.iter()
        .rev()
        .find_map(|e| match e {
            Effect::Persist(domain::PersistOp::Conversations(rows)) => {
                rows.iter().find(|c| c.id == cid("c1")).cloned()
            }
            _ => None,
        })
        .expect("stored row")
}

fn assert_unread_at_nine(s: &WorkspaceState, fx: &[Effect]) {
    for c in [s.conversations[&cid("c1")].clone(), stored_row(fx)] {
        assert!(c.unread);
        assert_eq!(c.mentions, 1);
        assert_eq!(c.latest, Some(ts("9.000000")));
        assert_eq!(c.last_read, Some(ts("5.000000")));
    }
}

fn mention_at_nine() -> Message {
    mentioning(msg("c1", "9.000000", "yo"), Mention::User(uid("me")))
}

/// Starting: the sidebar is painted from the cache, the self user is not known
/// until the bootstrap answers, and a message arrives in between.
#[test]
fn a_bootstrap_older_than_a_live_post_keeps_it_unread_at_start() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![read_to_five()],
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
    post(&mut s, mention_at_nine());
    let fx = boot(&mut s, vec![read_to_five()]);
    assert_unread_at_nine(&s, &fx);
}

/// A later bootstrap (retry, cleared cache) with the self user known.
#[test]
fn a_bootstrap_older_than_a_live_post_keeps_it_unread() {
    let mut s = state_with(vec![read_to_five()]);
    post(&mut s, mention_at_nine());
    let fx = boot(&mut s, vec![read_to_five()]);
    assert_unread_at_nine(&s, &fx);
}

#[test]
fn a_bootstrap_whose_marker_covers_a_live_post_marks_it_read() {
    let mut s = state_with(vec![read_to_five()]);
    post(&mut s, mention_at_nine());
    let mut answer = read_to_five();
    answer.last_read = Some(ts("9.000000"));
    let fx = boot(&mut s, vec![answer]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(!c.unread);
        assert_eq!(c.mentions, 0);
        assert_eq!(c.latest, Some(ts("9.000000")));
    }
}

#[test]
fn the_other_fields_of_an_older_bootstrap_still_win() {
    let mut s = state_with(vec![read_to_five()]);
    post(&mut s, mention_at_nine());
    let mut answer = read_to_five();
    answer.name = Arc::from("renamed");
    answer.topic = Arc::from("new topic");
    answer.is_member = false;
    let fx = boot(&mut s, vec![answer]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert_eq!(&*c.name, "renamed");
        assert_eq!(&*c.topic, "new topic");
        assert!(!c.is_member);
        assert!(c.unread);
    }
}

/// A cached unread conversation whose latest message was deleted while the app
/// was closed: the bootstrap is behind its `latest`, so it stays unread until a
/// marker reaches that. Opening it marks it read up to there.
#[test]
fn opening_clears_a_cached_unread_whose_latest_was_deleted() {
    let mut cached = read_to_five();
    cached.latest = Some(ts("9.000000"));
    cached.unread = true;
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![cached],
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
    boot(&mut s, vec![read_to_five()]);
    assert!(s.conversations[&cid("c1")].unread);
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert_eq!(mark_reads(&fx), ["9.000000"]);
    assert!(!s.conversations[&cid("c1")].unread);
}

/// Starting: the cache is painted and no bootstrap has answered.
fn painted(c: domain::Conversation) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![c],
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
    s
}

fn read_marker(s: &mut WorkspaceState, at: &str) {
    reduce(
        s,
        Input::Provider(ProviderEvent::ReadMarker {
            conversation: cid("c1"),
            ts: ts(at),
        }),
    );
}

#[test]
fn a_marker_before_the_first_bootstrap_keeps_a_held_post_read() {
    let mut s = painted(read_to_five());
    post(&mut s, mention_at_nine());
    read_marker(&mut s, "9.000000");
    let fx = boot(&mut s, vec![read_to_five()]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(!c.unread);
        assert_eq!(c.mentions, 0);
        assert_eq!(c.latest, Some(ts("9.000000")));
        assert_eq!(c.last_read, Some(ts("9.000000")));
    }
}

#[test]
fn a_marker_before_the_first_bootstrap_reaches_only_some_held_posts() {
    let mut s = painted(read_to_five());
    let me = Mention::User(uid("me"));
    post(&mut s, mentioning(msg("c1", "8.000000", "a"), me.clone()));
    post(&mut s, mention_at_nine());
    read_marker(&mut s, "8.000000");
    let fx = boot(&mut s, vec![read_to_five()]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(c.unread);
        assert_eq!(c.mentions, 1);
        assert_eq!(c.last_read, Some(ts("8.000000")));
    }
}

#[test]
fn a_held_post_in_the_watched_conversation_is_marked_read_once() {
    let mut s = painted(read_to_five());
    focus(&mut s, Some("c1"), true, true);
    let at_once = post(&mut s, mention_at_nine());
    assert_eq!(mark_reads(&at_once), ["9.000000"]);
    let mut answer = read_to_five();
    answer.latest = Some(ts("9.000000"));
    answer.unread = true;
    answer.mentions = 1;
    let fx = boot(&mut s, vec![answer]);
    assert!(mark_reads(&fx).is_empty());
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(!c.unread);
        assert_eq!(c.mentions, 0);
        assert_eq!(c.last_read, Some(ts("9.000000")));
    }
}

#[test]
fn the_newest_held_posts_are_the_ones_counted() {
    let mut s = painted(read_to_five());
    for i in 10..35 {
        let m = msg("c1", &format!("{i}.000000"), "a");
        post(&mut s, mentioning(m, Mention::User(uid("me"))));
    }
    // The bootstrap covers the 20th post.
    let mut answer = read_to_five();
    answer.latest = Some(ts("29.000000"));
    boot(&mut s, vec![answer]);
    assert_eq!(s.conversations[&cid("c1")].mentions, 5);
}

/// [`painted`] with the window of `c1` restored from the cache too.
fn painted_with_window(c: domain::Conversation) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![c],
            members: vec![],
            conversation: Some(cid("c1")),
            messages: vec![msg("c1", "5.000000", "old")],
        },
    );
    s
}

/// Posts at 8 and 9 held, a marker at 8, then the older bootstrap: only the
/// post at 9 counts, with the window held.
fn partial_marker_with_window(c: domain::Conversation, m: Mention) {
    let mut s = painted_with_window(c.clone());
    for at in ["8.000000", "9.000000"] {
        let mut post_ = msg("c1", at, "a");
        if c.kind == ConversationKind::Channel {
            post_.mentions = Arc::from([m.clone()]);
        }
        post(&mut s, post_);
    }
    read_marker(&mut s, "8.000000");
    let fx = boot(&mut s, vec![c]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(c.unread);
        assert_eq!(c.mentions, 1);
        assert_eq!(c.last_read, Some(ts("8.000000")));
    }
}

#[test]
fn a_partial_marker_counts_a_held_mention_once_with_a_window() {
    partial_marker_with_window(read_to_five(), Mention::User(uid("me")));
}

#[test]
fn a_partial_marker_counts_a_held_direct_message_once_with_a_window() {
    let mut d = read_to_five();
    d.kind = ConversationKind::Direct;
    partial_marker_with_window(d, Mention::User(uid("me")));
}

/// Marking unread after a marker, both before the first bootstrap: the user's
/// choice stays.
#[test]
fn a_held_marker_does_not_undo_a_later_mark_unread() {
    let mut s = painted_with_window(read_to_five());
    post(&mut s, mention_at_nine());
    read_marker(&mut s, "9.000000");
    reduce(
        &mut s,
        Input::MarkUnread(domain::MessageId {
            conversation: cid("c1"),
            ts: ts("9.000000"),
        }),
    );
    let fx = boot(&mut s, vec![read_to_five()]);
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(c.unread);
        assert!(c.last_read < Some(ts("9.000000")));
    }
}

#[test]
fn a_held_post_in_the_watched_conversation_stays_read_after_an_older_bootstrap() {
    let mut s = painted_with_window(read_to_five());
    focus(&mut s, Some("c1"), true, true);
    let at_once = post(&mut s, mention_at_nine());
    assert_eq!(mark_reads(&at_once), ["9.000000"]);
    let fx = boot(&mut s, vec![read_to_five()]);
    assert!(mark_reads(&fx).is_empty());
    for c in [s.conversations[&cid("c1")].clone(), stored_row(&fx)] {
        assert!(!c.unread);
        assert_eq!(c.mentions, 0);
        assert_eq!(c.last_read, Some(ts("9.000000")));
    }
}
