//! Edits, replacements, thread summaries and deleted files reach every held
//! copy of a message: channel window, open thread replies and roots.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{
    Changed, DeliveryState, Effect, FileId, FileKind, FileRef, HistoryPage, Input, Message,
    PersistOp, ProviderEvent, ProviderExt, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn reply(t: &str) -> Message {
    let mut m = msg("c1", t, "reply");
    m.thread_root = Some(ts("1.000000"));
    m
}

fn file(id: &str) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from("a.png"),
        title: None,
        mime: Arc::from("image/png"),
        size: 1,
        kind: FileKind::Image,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

/// A channel window with the root, and its thread open with one reply.
fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    let mut root = msg("c1", "1.000000", "root");
    root.files = Arc::from([file("F1")]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![root.clone()],
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(&mut s, Input::OpenThread(mid("c1", "1.000000")));
    let mut r = reply("2.000000");
    r.files = Arc::from([file("F1")]);
    reduce(
        &mut s,
        Input::RepliesLoaded {
            root: mid("c1", "1.000000"),
            page: HistoryPage {
                messages: vec![root, r],
                has_more: false,
                thread_read: None,
            },
        },
    );
    s
}

fn thread(s: &WorkspaceState) -> &domain::ThreadWindow {
    &s.threads[&mid("c1", "1.000000")]
}

fn has(fx: &[Effect], c: &Changed) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Changed(x) if x == c))
}

#[test]
fn edit_reaches_thread_reply_root_and_channel_copy() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageEdited {
            id: mid("c1", "2.000000"),
            text: Arc::from("new"),
            plain: Arc::from("new plain"),
            edited: ts("3.000000"),
        }),
    );
    let r = &thread(&s).replies.messages()[0];
    assert_eq!((&*r.text, &*r.plain), ("new", "new plain"));
    assert_eq!(r.edited, Some(ts("3.000000")));
    assert!(has(&fx, &Changed::Thread(mid("c1", "1.000000"))));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::EditMessage { plain, .. }) if &**plain == "new plain"
    )));
    // The root is held by the window and the thread.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageEdited {
            id: mid("c1", "1.000000"),
            text: Arc::from("root2"),
            plain: Arc::from("root2"),
            edited: ts("4.000000"),
        }),
    );
    assert_eq!(&*s.windows[&cid("c1")].messages()[0].text, "root2");
    assert_eq!(&*thread(&s).root.as_ref().unwrap().text, "root2");
}

#[test]
fn message_updated_replaces_every_copy_and_keeps_flags() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::PinChanged {
            id: mid("c1", "1.000000"),
            pinned: true,
        }),
    );
    assert!(s.windows[&cid("c1")].messages()[0].pinned);
    let mut new = msg("c1", "1.000000", "root");
    new.files = Arc::from([]);
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::MessageUpdated(new)));
    let w = &s.windows[&cid("c1")].messages()[0];
    assert!(w.files.is_empty() && w.pinned);
    assert!(thread(&s).root.as_ref().unwrap().files.is_empty());
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::ReplaceMessage(_))))
    );
}

#[test]
fn message_updated_without_client_msg_id_keeps_the_held_one() {
    let mut s = state();
    let mut first = msg("c1", "1.000000", "root");
    first.client_msg_id = Some(domain::test_support::cmid("cm"));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageUpdated(first)),
    );
    let new = msg("c1", "1.000000", "edited");
    reduce(&mut s, Input::Provider(ProviderEvent::MessageUpdated(new)));
    let w = &s.windows[&cid("c1")].messages()[0];
    assert_eq!(&*w.text, "edited");
    assert_eq!(w.client_msg_id, Some(domain::test_support::cmid("cm")));
    assert_eq!(
        thread(&s).root.as_ref().unwrap().client_msg_id,
        Some(domain::test_support::cmid("cm"))
    );
}

#[test]
fn thread_updated_sets_summary_on_held_roots() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::ThreadUpdated {
            root: mid("c1", "1.000000"),
            reply_count: 5,
            latest_reply: Some(ts("9.000000")),
            reply_users: Arc::from([uid("u2")]),
        }),
    );
    let w = &s.windows[&cid("c1")].messages()[0];
    assert_eq!(w.reply_count, 5);
    assert_eq!(w.latest_reply, Some(ts("9.000000")));
    assert_eq!(thread(&s).root.as_ref().unwrap().reply_count, 5);
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::ThreadSummary { reply_count: 5, .. })
    )));
}

#[test]
fn file_deleted_tombstones_every_copy_and_persists() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::FileDeleted(FileId(Arc::from("F1")))),
    );
    assert!(s.windows[&cid("c1")].messages()[0].files[0].tombstone);
    assert!(thread(&s).replies.messages()[0].files[0].tombstone);
    assert!(thread(&s).root.as_ref().unwrap().files[0].tombstone);
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    assert!(has(&fx, &Changed::Thread(mid("c1", "1.000000"))));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::FileDeleted(_))))
    );
}

#[test]
fn file_changed_patches_the_file_and_keeps_reactions_and_replies() {
    let mut s = state();
    let root = mid("c1", "1.000000");
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ReactionChanged {
            id: root.clone(),
            emoji: domain::EmojiRef {
                shortcode: Arc::from("+1"),
                unicode: None,
                skin_tone: None,
            },
            user: uid("u2"),
            added: true,
        }),
    );
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::ThreadUpdated {
            root: root.clone(),
            reply_count: 3,
            latest_reply: Some(ts("5.000000")),
            reply_users: Arc::from([uid("u2")]),
        }),
    );
    let mut fresh = file("F1");
    fresh.name = Arc::from("renamed.png");
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::FileChanged(fresh)));
    for m in [
        &s.windows[&cid("c1")].messages()[0],
        thread(&s).root.as_ref().unwrap(),
    ] {
        assert_eq!(&*m.files[0].name, "renamed.png");
        assert_eq!(m.reactions.len(), 1);
        assert_eq!(m.reply_count, 3);
    }
    assert_eq!(
        &*thread(&s).replies.messages()[0].files[0].name,
        "renamed.png"
    );
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    let persisted: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Persist(PersistOp::ReplaceMessage(m)) => Some(m),
            _ => None,
        })
        .collect();
    assert_eq!(persisted.len(), 2, "root and reply, once each");
    let r = persisted.iter().find(|m| m.id == root).unwrap();
    assert_eq!(r.reactions.len(), 1);
    assert_eq!(r.reply_count, 3);
}

#[test]
fn file_changed_for_a_file_nobody_holds_persists_nothing() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::FileChanged(file("F9"))),
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::Persist(_))));
}

fn page(c: &str, msgs: Vec<Message>) -> Input {
    Input::HistoryLoaded {
        conversation: cid(c),
        page: HistoryPage {
            messages: msgs,
            has_more: false,
            thread_read: None,
        },
    }
}

fn texts(s: &WorkspaceState, c: &str) -> Vec<String> {
    s.windows[&cid(c)]
        .messages()
        .iter()
        .map(|m| m.text.to_string())
        .collect()
}

#[test]
fn reconnect_refetches_the_open_channel_and_drops_what_was_deleted() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    s.conversations.insert(cid("c2"), conv("c2", "random"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "M"),
                msg("c1", "2.000000", "N"),
                msg("c1", "3.000000", "O"),
            ],
        ),
    );
    // A window nobody looks at is not refetched.
    reduce(&mut s, Input::Open(cid("c2")));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, page("c2", vec![msg("c2", "1.000000", "other")]));
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    let fetches: Vec<_> = fx
        .iter()
        .filter(|e| matches!(e, Effect::FetchHistory { .. }))
        .collect();
    assert_eq!(fetches.len(), 1, "{fx:?}");
    assert!(matches!(
        fetches[0],
        Effect::FetchHistory { conversation, before: None } if *conversation == cid("c1")
    ));

    let fx = reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "M edited"),
                msg("c1", "3.000000", "O"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["M edited", "O"]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", "2.000000")
    )));
}

#[test]
fn a_refetch_reconciles_a_window_the_cache_painted() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("c1")),
            messages: vec![
                msg("c1", "1.000000", "M"),
                msg("c1", "2.000000", "N"),
                msg("c1", "3.000000", "O"),
            ],
        },
    );
    // Opening trusts the painted window: nothing is fetched.
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchHistory { .. })));
    let fx = reduce(&mut s, Input::Refetch(cid("c1")));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::FetchHistory { conversation, before: None } if *conversation == cid("c1")
    )));
    let fx = reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "M edited"),
                msg("c1", "3.000000", "O"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["M edited", "O"]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", "2.000000")
    )));
}

#[test]
fn a_refetch_of_a_window_that_holds_nothing_asks_for_nothing() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    assert!(reduce(&mut s, Input::Refetch(cid("c1"))).is_empty());
}

#[test]
fn a_page_keeps_unsent_rows_and_rows_outside_its_span() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "old"),
                msg("c1", "5.000000", "a"),
                msg("c1", "6.000000", "b"),
            ],
        ),
    );
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("c1"),
            text: Arc::from("unsent"),
            thread: None,
            id: domain::test_support::cmid("x"),
            now: ts("9.000000"),
            now_ms: 9000,
        },
    );
    reduce(&mut s, page("c1", vec![msg("c1", "6.000000", "b")]));
    assert_eq!(texts(&s, "c1"), vec!["old", "a", "b", "unsent"]);
}

fn refetching(texts_ts: &[&str]) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, Input::Open(cid("c1")));
    let all: Vec<Message> = texts_ts.iter().map(|t| msg("c1", t, t)).collect();
    reduce(&mut s, page("c1", all));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::FetchHistory { .. })));
    s
}

#[test]
fn a_confirmed_row_newer_than_the_refetched_page_survives() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    // A send delivered while the page was in flight.
    post(&mut s, msg("c1", "4.000000", "fresh"));
    let fx = reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "1.000000"),
                msg("c1", "3.000000", "3.000000"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["1.000000", "3.000000", "fresh"]);
    assert!(!fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", "4.000000")
    )));
}

fn post(s: &mut WorkspaceState, m: Message) {
    reduce(s, Input::Provider(ProviderEvent::MessagePosted(m)));
}

fn reconnect(s: &mut WorkspaceState) {
    reduce(
        s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
}

fn page_of(texts_ts: &[&str]) -> Input {
    page("c1", texts_ts.iter().map(|t| msg("c1", t, t)).collect())
}

fn assert_forgot(fx: &[Effect], t: &str) {
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", t)
    )));
}

fn send(s: &mut WorkspaceState, id: &str, at: &str, text: &str) {
    reduce(
        s,
        Input::Send {
            conversation: cid("c1"),
            text: Arc::from(text),
            thread: None,
            id: domain::test_support::cmid(id),
            now: ts(at),
            now_ms: 9000,
        },
    );
}

#[test]
fn the_newest_message_deleted_while_offline_goes_after_the_refetch() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    let fx = reduce(&mut s, page_of(&["1.000000", "2.000000"]));
    assert_eq!(texts(&s, "c1"), vec!["1.000000", "2.000000"]);
    assert_forgot(&fx, "3.000000");
}

#[test]
fn the_last_two_messages_deleted_while_offline_go_after_the_refetch() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    let fx = reduce(&mut s, page_of(&["1.000000"]));
    assert_eq!(texts(&s, "c1"), vec!["1.000000"]);
    assert_forgot(&fx, "2.000000");
    assert_forgot(&fx, "3.000000");
}

/// What arrived or was sent after the reconnect is above the newest row held
/// then, and unsent rows are never a deletion.
#[test]
fn rows_newer_than_the_reconnect_and_unsent_rows_survive_the_prune() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    post(&mut s, msg("c1", "4.000000", "live"));
    send(&mut s, "d", "9.000000", "sent");
    let mut delivered = msg("c1", "5.000000", "sent");
    delivered.author = Some(uid("me"));
    delivered.client_msg_id = Some(domain::test_support::cmid("d"));
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: domain::test_support::cmid("d"),
            result: Ok(delivered),
        },
    );
    send(&mut s, "f", "10.000000", "failed");
    reduce(
        &mut s,
        Input::SendFinished {
            conversation: cid("c1"),
            id: domain::test_support::cmid("f"),
            result: Err(domain::ProviderError::NotAllowed("no".into())),
        },
    );
    send(&mut s, "p", "11.000000", "sending");
    reduce(&mut s, page_of(&["1.000000", "2.000000"]));
    assert_eq!(
        texts(&s, "c1"),
        vec!["1.000000", "2.000000", "live", "sent", "failed", "sending"]
    );
    let rows = s.windows[&cid("c1")].messages();
    assert!(matches!(rows[4].state, DeliveryState::Failed(_)));
    assert_eq!(rows[5].state, DeliveryState::Pending);
}

/// A row that arrived live between two reconnects can be deleted during the
/// second gap, before the first page landed.
#[test]
fn a_second_reconnect_before_the_page_lands_moves_the_prune_bound() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    post(&mut s, msg("c1", "4.000000", "4.000000"));
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    reconnect(&mut s);
    let fx = reduce(&mut s, page_of(&["1.000000", "2.000000", "3.000000"]));
    assert_eq!(texts(&s, "c1"), vec!["1.000000", "2.000000", "3.000000"]);
    assert_forgot(&fx, "4.000000");
}

/// A conversation not on screen is fetched when it is opened again, with the
/// bound its own window had at the reconnect.
#[test]
fn a_conversation_opened_later_drops_its_deleted_newest_message() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    s.conversations.insert(cid("c2"), conv("c2", "random"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, page_of(&["1.000000", "2.000000"]));
    reduce(&mut s, Input::Open(cid("c2")));
    reduce(&mut s, page("c2", vec![msg("c2", "7.000000", "other")]));
    reconnect(&mut s);
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, page_of(&["1.000000"]));
    assert_eq!(texts(&s, "c1"), vec!["1.000000"]);
    assert_eq!(texts(&s, "c2"), vec!["other"]);
}

#[test]
fn an_older_page_landing_first_leaves_the_refetch_to_prune() {
    let mut s = refetching(&["5.000000", "6.000000", "7.000000"]);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.000000", "1.000000")],
                has_more: true,
                thread_read: None,
            },
        },
    );
    assert_eq!(s.windows[&cid("c1")].messages().len(), 4);
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![
                    msg("c1", "5.000000", "5.000000"),
                    msg("c1", "7.000000", "7.000000"),
                ],
                has_more: true,
                thread_read: None,
            },
        },
    );
    assert_eq!(texts(&s, "c1"), vec!["1.000000", "5.000000", "7.000000"]);
}

#[test]
fn a_failed_refetch_does_not_prune_a_later_page() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    reduce(&mut s, Input::HistoryFailed(cid("c1")));
    reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "1.000000"),
                msg("c1", "3.000000", "3.000000"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1").len(), 3);
}

#[test]
fn a_disconnect_drops_a_pending_refetch() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "1.000000"),
                msg("c1", "3.000000", "3.000000"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1").len(), 3);
}

#[test]
fn a_pruned_unread_message_clears_its_count() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    let mut d = conv("d1", "ann");
    d.kind = domain::ConversationKind::Direct;
    s.conversations.insert(cid("d1"), d);
    reduce(&mut s, Input::Open(cid("d1")));
    reduce(&mut s, page("d1", vec![msg("d1", "1.000000", "a")]));
    post(&mut s, msg("d1", "2.000000", "b"));
    post(&mut s, msg("d1", "3.000000", "c"));
    let before = s.conversations[&cid("d1")].mentions;
    assert!(before >= 2);
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    reduce(
        &mut s,
        page(
            "d1",
            vec![msg("d1", "1.000000", "a"), msg("d1", "3.000000", "c")],
        ),
    );
    assert_eq!(s.conversations[&cid("d1")].mentions, before - 1);
}

fn painted(rows: Vec<Message>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("c1")),
            messages: rows,
        },
    );
    reduce(&mut s, Input::KeptPainted(cid("c1")));
    s
}

fn more(c: &str, msgs: Vec<Message>) -> Input {
    Input::HistoryLoaded {
        conversation: cid(c),
        page: HistoryPage {
            messages: msgs,
            has_more: true,
            thread_read: None,
        },
    }
}

#[test]
fn a_refetch_page_that_misses_the_painted_rows_marks_the_hole() {
    let mut s = painted(vec![
        msg("c1", "98.000000", "x98"),
        msg("c1", "99.000000", "x99"),
        msg("c1", "100.000000", "x100"),
    ]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    let fx = reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "1051.000000", "n1051"),
                msg("c1", "1052.000000", "n1052"),
            ],
        ),
    );
    assert_eq!(
        texts(&s, "c1"),
        vec!["n1051", "n1052"],
        "no hole on screen: the kept rows below it are left to scrolling up"
    );
    assert!(s.windows[&cid("c1")].has_more_before());
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::AddGap(g))
            if g.conversation == cid("c1")
                && g.after == ts("100.000000")
                && g.before == ts("1051.000000")
    )));
}

#[test]
fn a_page_reconciles_a_painted_window_even_after_an_older_page_landed() {
    let mut s = painted(vec![
        msg("c1", "10.000000", "ten"),
        msg("c1", "11.000000", "eleven"),
        msg("c1", "12.000000", "twelve"),
    ]);
    // Scrolling up before the server answered: a store page marks it loaded.
    reduce(&mut s, more("c1", vec![msg("c1", "5.000000", "five")]));
    let fx = reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "10.000000", "ten"),
                msg("c1", "12.000000", "twelve"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["five", "ten", "twelve"]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", "11.000000")
    )));
    assert!(!s.windows[&cid("c1")].is_painted(), "reconciled");
}

#[test]
fn a_failed_page_leaves_the_painted_window_to_reconcile_later() {
    let mut s = painted(vec![msg("c1", "10.000000", "ten")]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(&mut s, Input::HistoryFailed(cid("c1")));
    assert!(s.windows[&cid("c1")].is_painted());
}

#[test]
fn a_late_cache_answer_does_not_paint_a_conversation_the_server_answered_empty() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, page("c1", Vec::new()));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("c1")),
            messages: vec![msg("c1", "1.000000", "stale")],
        },
    );
    assert!(texts(&s, "c1").is_empty());
}

#[test]
fn reconnect_refetches_an_open_empty_conversation() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, page("c1", Vec::new()));
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    assert!(
        fx.iter().any(|e| matches!(
            e,
            Effect::FetchHistory { conversation, before: None } if *conversation == cid("c1")
        )),
        "{fx:?}"
    );
}

#[test]
fn an_empty_page_clears_what_the_server_no_longer_has() {
    let mut s = painted(vec![
        msg("c1", "10.000000", "ten"),
        msg("c1", "11.000000", "eleven"),
    ]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    let fx = reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: Vec::new(),
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert!(texts(&s, "c1").is_empty(), "history cleared on the server");
    let w = &s.windows[&cid("c1")];
    assert!(!w.is_painted() && !w.has_more_before());
    let deleted = fx
        .iter()
        .filter(|e| matches!(e, Effect::Persist(PersistOp::DeleteMessage(_))))
        .count();
    assert_eq!(deleted, 2, "the store forgets them too");
}

#[test]
fn a_live_post_does_not_hide_the_hole_under_the_refetch_page() {
    let mut s = painted(vec![
        msg("c1", "98.000000", "x98"),
        msg("c1", "99.000000", "x99"),
        msg("c1", "100.000000", "x100"),
    ]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(msg(
            "c1",
            "400.000000",
            "live",
        ))),
    );
    let fx = reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "351.000000", "n351"),
                msg("c1", "360.000000", "n360"),
                msg("c1", "400.000000", "live"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["n351", "n360", "live"]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::AddGap(g))
            if g.after == ts("100.000000") && g.before == ts("351.000000")
    )));
}

#[test]
fn a_catch_up_that_fills_a_refetch_hole_closes_its_gap() {
    let mut s = painted(vec![msg("c1", "100.000000", "x100")]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(&mut s, more("c1", vec![msg("c1", "351.000000", "n351")]));
    let fx = reduce(
        &mut s,
        Input::CaughtUp(domain::sync::CatchUpResult {
            conversation: cid("c1"),
            after: ts("100.000000"),
            messages: vec![msg("c1", "200.000000", "mid")],
            gap: None,
        }),
    );
    assert!(
        fx.iter().any(|e| matches!(
            e,
            Effect::Persist(PersistOp::CloseGap(g))
                if g.after == ts("100.000000") && g.before == ts("351.000000")
        )),
        "{fx:?}"
    );
}

#[test]
fn a_page_does_not_join_a_painted_window_that_detached() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 3);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("c1")),
            messages: vec![
                msg("c1", "10.000000", "t10"),
                msg("c1", "11.000000", "t11"),
                msg("c1", "12.000000", "t12"),
            ],
        },
    );
    reduce(&mut s, Input::KeptPainted(cid("c1")));
    // Scrolling up past the capacity before the server answered.
    reduce(
        &mut s,
        more(
            "c1",
            vec![msg("c1", "8.000000", "t8"), msg("c1", "9.000000", "t9")],
        ),
    );
    assert!(!s.windows[&cid("c1")].is_live());
    let fx = reduce(
        &mut s,
        more(
            "c1",
            vec![msg("c1", "12.000000", "t12"), msg("c1", "13.000000", "t13")],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["t8", "t9", "t10"], "no false join");
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::Page { .. }))),
        "the store still keeps the page"
    );
}

#[test]
fn a_hole_replace_keeps_unsent_messages_and_posts_newer_than_the_page() {
    let mut s = painted(vec![msg("c1", "100.000000", "x100")]);
    s.self_user = Some(uid("me"));
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("c1"),
            text: Arc::from("unsent"),
            thread: None,
            id: domain::ClientMsgId(Arc::from("k1")),
            now: ts("9999.000000"),
            now_ms: 9_999_000,
        },
    );
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(msg(
            "c1",
            "500.000000",
            "newer",
        ))),
    );
    reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "351.000000", "n351"),
                msg("c1", "400.000000", "n400"),
            ],
        ),
    );
    assert_eq!(
        texts(&s, "c1"),
        vec!["n351", "n400", "newer", "unsent"],
        "no kept row under the hole; what was sent or posted since stays"
    );
}

#[test]
fn an_empty_load_more_answer_does_not_spend_the_unpainted_refetch() {
    let mut s = refetching(&["1.000000", "2.000000", "3.000000"]);
    // Load more reached the start of the history while the refetch is in flight.
    reduce(&mut s, page("c1", Vec::new()));
    let fx = reduce(
        &mut s,
        page(
            "c1",
            vec![
                msg("c1", "1.000000", "1.000000"),
                msg("c1", "3.000000", "3.000000"),
            ],
        ),
    );
    assert_eq!(texts(&s, "c1"), vec!["1.000000", "3.000000"]);
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::DeleteMessage(id)) if *id == mid("c1", "2.000000")
    )));
}

fn older(c: &str, before: &str, msgs: Vec<Message>, has_more: bool) -> Input {
    Input::OlderLoaded {
        conversation: cid(c),
        before: ts(before),
        page: HistoryPage {
            messages: msgs,
            has_more,
            thread_read: None,
        },
    }
}

#[test]
fn an_empty_older_page_does_not_reconcile_a_painted_window_being_refetched() {
    let mut s = painted(vec![msg("c1", "10.000000", "ten")]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(&mut s, older("c1", "10.000000", Vec::new(), false));
    assert_eq!(texts(&s, "c1"), vec!["ten"], "nothing forgotten");
    assert!(s.windows[&cid("c1")].is_painted(), "still to reconcile");
    // The refetch's own empty newest page then does.
    reduce(&mut s, page("c1", Vec::new()));
    assert!(texts(&s, "c1").is_empty());
}

#[test]
fn an_older_page_under_a_window_a_hole_just_replaced_is_stored_not_shown_and_asked_again() {
    let mut s = painted(vec![
        msg("c1", "98.000000", "x98"),
        msg("c1", "99.000000", "x99"),
        msg("c1", "100.000000", "x100"),
    ]);
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "351.000000", "n351"),
                msg("c1", "400.000000", "n400"),
            ],
        ),
    );
    // Load more was asked below 98 before the newest page landed.
    let fx = reduce(
        &mut s,
        older("c1", "98.000000", vec![msg("c1", "97.000000", "x97")], true),
    );
    assert_eq!(
        texts(&s, "c1"),
        vec!["n351", "n400"],
        "no row below the hole"
    );
    assert!(
        fx.iter().any(|e| matches!(
            e,
            Effect::Persist(PersistOp::Messages { messages, .. }) if messages.len() == 1
        )),
        "the rows are still kept by the store"
    );
    assert_eq!(
        asks_older(&fx),
        vec![(cid("c1"), Some(ts("351.000000")))],
        "asked again below the new window's oldest row"
    );
}

#[test]
fn an_older_page_that_joins_the_oldest_row_is_inserted() {
    let mut s = painted(vec![msg("c1", "98.000000", "x98")]);
    reduce(
        &mut s,
        older("c1", "98.000000", vec![msg("c1", "97.000000", "x97")], true),
    );
    assert_eq!(texts(&s, "c1"), vec!["x97", "x98"]);
}

#[test]
fn each_painted_window_is_reconciled_by_its_own_newest_page() {
    let mut s = painted(vec![msg("c1", "10.000000", "ten")]);
    s.conversations.insert(cid("c2"), conv("c2", "random"));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: Vec::new(),
            members: Vec::new(),
            conversation: Some(cid("c2")),
            messages: vec![msg("c2", "20.000000", "twenty")],
        },
    );
    reduce(&mut s, Input::KeptPainted(cid("c2")));
    reduce(&mut s, Input::Refetch(cid("c1")));
    reduce(&mut s, Input::Refetch(cid("c2")));
    // c1's page lands while the refetch slot holds c2: it is empty.
    reduce(&mut s, page("c1", Vec::new()));
    assert!(texts(&s, "c1").is_empty(), "c1 forgot what the server lost");
    assert!(!s.windows[&cid("c1")].is_painted());
}

fn asks_older(fx: &[Effect]) -> Vec<(domain::ConversationId, Option<domain::MessageTs>)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::FetchHistory {
                conversation,
                before,
            } => Some((conversation.clone(), before.clone())),
            _ => None,
        })
        .collect()
}

/// Three rows (10, 11, 12) in a window of three, with history before them.
fn full_window() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 3);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(
        &mut s,
        more(
            "c1",
            vec![
                msg("c1", "10.000000", "t10"),
                msg("c1", "11.000000", "t11"),
                msg("c1", "12.000000", "t12"),
            ],
        ),
    );
    s
}

fn the_older_page() -> Vec<Message> {
    vec![msg("c1", "8.000000", "t8"), msg("c1", "9.000000", "t9")]
}

#[test]
fn an_older_page_after_a_live_post_evicted_the_oldest_row_asks_again() {
    let mut s = full_window();
    // Load more was asked below 10; a live post pushes 10 out meanwhile.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(msg("c1", "13.000000", "t13"))),
    );
    assert_eq!(texts(&s, "c1"), vec!["t11", "t12", "t13"]);
    let fx = reduce(&mut s, older("c1", "10.000000", the_older_page(), true));
    assert_eq!(
        texts(&s, "c1"),
        vec!["t11", "t12", "t13"],
        "a page that does not join is not shown"
    );
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    assert_eq!(
        asks_older(&fx),
        vec![(cid("c1"), Some(ts("11.000000")))],
        "asked again below the window's oldest row now"
    );
}

#[test]
fn an_older_page_after_the_oldest_row_was_deleted_asks_again() {
    let mut s = full_window();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageDeleted(mid("c1", "10.000000"))),
    );
    let fx = reduce(&mut s, older("c1", "10.000000", the_older_page(), true));
    assert!(has(&fx, &Changed::Timeline(cid("c1"))));
    assert_eq!(asks_older(&fx), vec![(cid("c1"), Some(ts("11.000000")))]);
}

#[test]
fn a_page_that_does_not_join_asks_once_per_answer_and_a_joined_one_not_at_all() {
    let mut s = full_window();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessageDeleted(mid("c1", "10.000000"))),
    );
    // Two non-joining answers: one ask each, nothing more on its own.
    for _ in 0..2 {
        let fx = reduce(&mut s, older("c1", "10.000000", the_older_page(), true));
        assert_eq!(asks_older(&fx).len(), 1);
    }
    // The answer to the new ask joins: shown, no further ask.
    let fx = reduce(&mut s, older("c1", "11.000000", the_older_page(), true));
    assert!(asks_older(&fx).is_empty());
    assert!(texts(&s, "c1").contains(&"t9".to_string()));
}

#[test]
fn nothing_is_asked_again_when_the_window_has_no_more_before() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 3);
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, page("c1", vec![msg("c1", "11.000000", "t11")]));
    let fx = reduce(&mut s, older("c1", "10.000000", the_older_page(), true));
    assert!(asks_older(&fx).is_empty());
}

#[test]
fn an_older_page_joins_a_window_holding_only_unsent_rows() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(&mut s, Input::Open(cid("c1")));
    reduce(&mut s, more("c1", Vec::new()));
    reduce(
        &mut s,
        Input::Send {
            conversation: cid("c1"),
            text: Arc::from("unsent"),
            thread: None,
            id: domain::test_support::cmid("a"),
            now: ts("50.000000"),
            now_ms: 50_000,
        },
    );
    let w = &s.windows[&cid("c1")];
    assert!(w.has_more_before());
    // The hosts ask below the first row of any state.
    let asked = w.older_anchor().cloned().expect("a row to ask below");
    let fx = reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("c1"),
            before: asked,
            page: HistoryPage {
                messages: the_older_page(),
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert_eq!(texts(&s, "c1"), vec!["t8", "t9", "unsent"]);
    assert!(asks_older(&fx).is_empty());
}

#[test]
fn delete_file_is_only_requested_when_the_provider_has_it() {
    let mut s = state();
    let f = FileId(Arc::from("F1"));
    let fx = reduce(&mut s, Input::DeleteFile(f.clone()));
    assert!(
        fx.iter()
            .all(|e| !matches!(e, Effect::CallDeleteFile { .. }))
    );
    s.caps.delete_files = true;
    let fx = reduce(&mut s, Input::DeleteFile(f.clone()));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::CallDeleteFile { file } if *file == f))
    );
    // Nothing changes locally until the provider answers.
    assert!(!s.windows[&cid("c1")].messages()[0].files[0].tombstone);
}
