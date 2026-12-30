//! pins, bookmarks, saved items and the Threads inbox.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{
    Bookmark, BookmarkId, Bootstrap, CallOutput, Capabilities, Changed, Effect, HistoryPage,
    InboxThread, Input, Load, Loaded, MessageId, Page, Pin, ProviderCall, ProviderError,
    ProviderEvent, SavedChange, SavedFilter, SavedItem, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.now_unix = 1_700_000_000;
    s.caps.saved_manage = true;
    s.caps.saved_archive = true;
    // Most tests below drive the In progress tab; Active is the default.
    s.saved_filter = SavedFilter::InProgress;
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

fn hold(s: &mut WorkspaceState, ids: &[&str]) {
    let messages = ids.iter().map(|t| msg("c1", t, "hi")).collect();
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
}

fn held(s: &WorkspaceState, t: &str) -> domain::Message {
    s.windows[&cid("c1")]
        .messages()
        .iter()
        .find(|m| m.id == mid("c1", t))
        .cloned()
        .expect("held")
}

fn pin(t: &str) -> Pin {
    Pin {
        message: mid("c1", t),
        by: None,
        at: 5,
    }
}

fn item(t: &str) -> SavedItem {
    SavedItem {
        message: mid("c1", t),
        saved_at: 5,
        due: None,
        done: false,
        archived: false,
    }
}

fn item_done(t: &str) -> SavedItem {
    SavedItem {
        done: true,
        ..item(t)
    }
}

fn thread(t: &str) -> InboxThread {
    InboxThread {
        root: mid("c1", t),
        unread_replies: 1,
        mentions: 0,
        latest: ts(t),
    }
}

fn bookmark(id: &str) -> Bookmark {
    Bookmark {
        id: BookmarkId(Arc::from(id)),
        conversation: cid("c1"),
        title: Arc::from(id),
        link: Arc::from("https://example.com/x"),
        emoji: None,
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

fn finish(s: &mut WorkspaceState, call: ProviderCall, ok: bool) -> Vec<Effect> {
    reduce(
        s,
        Input::CallFinished {
            call,
            result: if ok {
                Ok(CallOutput::None)
            } else {
                Err(ProviderError::Network("x".into()))
            },
        },
    )
}

fn set_pinned(id: MessageId, pinned: bool) -> Input {
    Input::SetPinned { id, pinned }
}

#[test]
fn open_pins_loads_and_fetches_missing_messages() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    let fx = reduce(&mut s, Input::OpenPins(cid("c1")));
    assert!(matches!(loads(&fx)[..], [Load::Pins(_)]));
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![pin("1.1"), pin("2.2")]))),
    );
    assert!(has(&fx, Changed::Pins(cid("c1"))));
    // The held message is not fetched again; the missing one is, once.
    let l = loads(&fx);
    assert_eq!(l.len(), 1);
    assert!(matches!(&l[0], Load::Message(m) if *m == mid("c1", "2.2")));
    assert_eq!(s.pins[&cid("c1")].len(), 2);
    // Open again: already loaded, nothing to do.
    assert!(loads(&reduce(&mut s, Input::OpenPins(cid("c1")))).is_empty());
    // The answer lands in `referenced`.
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Message(msg("c1", "2.2", "old")))),
    );
    assert!(s.referenced.contains_key(&mid("c1", "2.2")));
    // An identical snapshot is not a change.
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![pin("1.1"), pin("2.2")]))),
    );
    assert!(!has(&fx, Changed::Pins(cid("c1"))));
    assert!(loads(&fx).is_empty());
}

#[test]
fn missing_message_fetches_are_capped_per_page() {
    let mut s = state();
    let pins: Vec<Pin> = (0..80).map(|i| pin(&format!("{}.1", i + 10))).collect();
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), pins))));
    assert_eq!(loads(&fx).len(), 50);
}

#[test]
fn pin_toggle_optimistic_and_rollback() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    reduce(&mut s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![]))));
    let id = mid("c1", "1.1");
    let fx = reduce(&mut s, set_pinned(id.clone(), true));
    assert!(held(&s, "1.1").pinned);
    assert_eq!(s.pins[&cid("c1")].len(), 1);
    assert!(has(&fx, Changed::Pins(cid("c1"))));
    assert!(has(&fx, Changed::Timeline(cid("c1"))));
    assert!(matches!(
        calls(&fx)[..],
        [ProviderCall::SetPinned { pinned: true, .. }]
    ));
    // The provider refuses: the truth is refetched, the flag is re-read.
    let fx = finish(
        &mut s,
        ProviderCall::SetPinned {
            id: id.clone(),
            pinned: true,
        },
        false,
    );
    let l = loads(&fx);
    assert!(l.iter().any(|x| matches!(x, Load::Pins(_))));
    assert!(l.iter().any(|x| matches!(x, Load::Message(m) if *m == id)));
    // The refetched truth says: not pinned.
    reduce(&mut s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![]))));
    let mut truth = msg("c1", "1.1", "hi");
    truth.pinned = false;
    reduce(&mut s, Input::Loaded(Ok(Loaded::Message(truth))));
    assert!(!held(&s, "1.1").pinned);
    assert!(s.pins[&cid("c1")].is_empty());
}

#[test]
fn concurrent_pin_writes_refetch_once_when_last_answer_arrives() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    let id = mid("c1", "1.1");
    let on = ProviderCall::SetPinned {
        id: id.clone(),
        pinned: true,
    };
    let off = ProviderCall::SetPinned {
        id: id.clone(),
        pinned: false,
    };
    reduce(&mut s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![]))));
    reduce(&mut s, set_pinned(id.clone(), true));
    reduce(&mut s, set_pinned(id, false));
    // First answer fails, one still in flight: no refetch yet.
    assert!(loads(&finish(&mut s, on, false)).is_empty());
    // Last answer arrives: refetch once.
    let fx = finish(&mut s, off, true);
    assert!(loads(&fx).iter().any(|l| matches!(l, Load::Pins(_))));
}

#[test]
fn pin_echo_is_noop() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    reduce(&mut s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![]))));
    let id = mid("c1", "1.1");
    reduce(&mut s, set_pinned(id.clone(), true));
    finish(
        &mut s,
        ProviderCall::SetPinned {
            id: id.clone(),
            pinned: true,
        },
        true,
    );
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::PinChanged {
            id: id.clone(),
            pinned: true,
        }),
    );
    assert!(fx.is_empty(), "{fx:?}");
    // A real change from elsewhere applies.
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::PinChanged { id, pinned: false }),
    );
    assert!(!held(&s, "1.1").pinned);
    assert!(has(&fx, Changed::Pins(cid("c1"))));
    assert!(has(&fx, Changed::Timeline(cid("c1"))));
}

#[test]
fn save_toggle_optimistic_and_rollback() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![],
                next: None,
            },
        ))),
    );
    let id = mid("c1", "1.1");
    let fx = reduce(
        &mut s,
        Input::SetSaved {
            id: id.clone(),
            saved: true,
        },
    );
    assert!(held(&s, "1.1").saved);
    assert_eq!(s.saved.as_ref().unwrap().items.len(), 1);
    assert!(has(&fx, Changed::Saved));
    let fx = finish(&mut s, ProviderCall::SetSaved { id, saved: true }, false);
    assert!(
        loads(&fx)
            .iter()
            .any(|l| matches!(l, Load::Saved { cursor: None, .. }))
    );
}

#[test]
fn saved_paging_appends() {
    let mut s = state();
    let fx = reduce(&mut s, Input::OpenSaved);
    assert!(matches!(loads(&fx)[..], [Load::Saved { cursor: None, .. }]));
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![item("1.1")],
                next: Some(Arc::from("c2")),
            },
        ))),
    );
    let fx = reduce(&mut s, Input::MoreSaved);
    match &loads(&fx)[..] {
        [
            Load::Saved {
                cursor: Some(c), ..
            },
        ] => assert_eq!(&**c, "c2"),
        other => panic!("{other:?}"),
    }
    // A second request while one is in flight is ignored.
    assert!(loads(&reduce(&mut s, Input::MoreSaved)).is_empty());
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![item("1.1"), item("2.2")],
                next: None,
            },
        ))),
    );
    assert!(has(&fx, Changed::Saved));
    let p = s.saved.as_ref().unwrap();
    assert_eq!(p.items.len(), 2, "duplicates are not appended twice");
    assert!(p.next.is_none());
    // No cursor left: nothing to load.
    assert!(loads(&reduce(&mut s, Input::MoreSaved)).is_empty());
}

#[test]
fn bookmarks_load_on_open() {
    let mut s = state();
    s.caps = Capabilities {
        bookmarks: true,
        ..Default::default()
    };
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert!(loads(&fx).iter().any(|l| matches!(l, Load::Bookmarks(_))));
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Bookmarks(cid("c1"), vec![bookmark("b1")]))),
    );
    // Loaded: opening again does not reload.
    let fx = reduce(&mut s, Input::Open(cid("c1")));
    assert!(!loads(&fx).iter().any(|l| matches!(l, Load::Bookmarks(_))));
    // Add: the provider's answer is inserted.
    let fx = reduce(
        &mut s,
        Input::AddBookmark {
            conversation: cid("c1"),
            title: Arc::from("t"),
            link: Arc::from("https://example.com/y"),
        },
    );
    let call = calls(&fx).remove(0);
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call,
            result: Ok(CallOutput::Bookmark(bookmark("b2"))),
        },
    );
    assert!(has(&fx, Changed::Bookmarks(cid("c1"))));
    assert_eq!(s.bookmarks[&cid("c1")].len(), 2);
    // Remove is optimistic; a failure refetches.
    let fx = reduce(
        &mut s,
        Input::RemoveBookmark {
            conversation: cid("c1"),
            id: BookmarkId(Arc::from("b1")),
        },
    );
    assert_eq!(s.bookmarks[&cid("c1")].len(), 1);
    assert!(has(&fx, Changed::Bookmarks(cid("c1"))));
    let call = calls(&fx).remove(0);
    let fx = finish(&mut s, call, false);
    assert!(loads(&fx).iter().any(|l| matches!(l, Load::Bookmarks(_))));
}

#[test]
fn inbox_refreshes_on_thread_read_only_when_loaded() {
    let mut s = state();
    let marker = ProviderEvent::ThreadReadMarker {
        root: mid("c1", "1.1"),
        ts: ts("1.2"),
    };
    // Not loaded: nothing.
    assert!(loads(&reduce(&mut s, Input::Provider(marker.clone()))).is_empty());
    assert!(
        loads(&reduce(
            &mut s,
            Input::Provider(ProviderEvent::ThreadInboxChanged)
        ))
        .is_empty()
    );
    let fx = reduce(&mut s, Input::OpenThreadInbox);
    assert!(matches!(
        loads(&fx)[..],
        [Load::ThreadInbox { cursor: None }]
    ));
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::ThreadInbox(Page {
            items: vec![thread("1.1")],
            next: None,
        }))),
    );
    let fx = reduce(&mut s, Input::Provider(marker.clone()));
    assert!(matches!(
        loads(&fx)[..],
        [Load::ThreadInbox { cursor: None }]
    ));
    // A burst while one refresh is in flight coalesces into one more.
    assert!(loads(&reduce(&mut s, Input::Provider(marker))).is_empty());
    assert!(
        loads(&reduce(
            &mut s,
            Input::Provider(ProviderEvent::ThreadInboxChanged)
        ))
        .is_empty()
    );
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::ThreadInbox(Page {
            items: vec![thread("1.1"), thread("2.2")],
            next: None,
        }))),
    );
    assert!(has(&fx, Changed::ThreadInbox));
    assert!(matches!(
        loads(&fx)
            .iter()
            .filter(|l| matches!(l, Load::ThreadInbox { .. }))
            .count(),
        1
    ));
}

#[test]
fn referenced_is_bounded_and_cleared_when_lean() {
    // Pins whose messages arrive one by one.
    let mut s = state();
    for i in 0..520u32 {
        let t = format!("{}.1", i + 10);
        reduce(
            &mut s,
            Input::Loaded(Ok(Loaded::Pins(cid("c1"), vec![pin(&t)]))),
        );
        reduce(
            &mut s,
            Input::Loaded(Ok(Loaded::Message(msg("c1", &t, "x")))),
        );
    }
    assert_eq!(s.referenced.len(), 500);
    // The oldest were dropped first.
    assert!(!s.referenced.contains_key(&mid("c1", "10.1")));
    assert!(s.referenced.contains_key(&mid("c1", "529.1")));
    reduce(&mut s, Input::SetLean(true));
    assert!(s.referenced.is_empty());
    // An answer that lands while lean is not kept.
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Message(msg("c1", "9.1", "x")))),
    );
    assert!(s.referenced.is_empty());
}

// ---- review fixes ---------------------------------------------------------

fn pins_loaded(s: &mut WorkspaceState, ts: &[&str]) -> Vec<Effect> {
    let list = ts.iter().map(|t| pin(t)).collect();
    reduce(s, Input::Loaded(Ok(Loaded::Pins(cid("c1"), list))))
}

fn saved_loaded(s: &mut WorkspaceState, ts: &[&str], next: Option<&str>) -> Vec<Effect> {
    reduce(
        s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: ts.iter().map(|t| item(t)).collect(),
                next: next.map(Arc::from),
            },
        ))),
    )
}

fn bookmarks_loaded(s: &mut WorkspaceState, ids: &[&str]) -> Vec<Effect> {
    let list = ids.iter().map(|i| bookmark(i)).collect();
    reduce(s, Input::Loaded(Ok(Loaded::Bookmarks(cid("c1"), list))))
}

fn msg_load_count(fx: &[Effect]) -> usize {
    loads(fx)
        .iter()
        .filter(|l| matches!(l, Load::Message(_)))
        .count()
}

#[test]
fn lean_sends_no_message_loads_and_wake_fetches_missing() {
    let mut s = state();
    pins_loaded(&mut s, &["1.1"]);
    saved_loaded(&mut s, &["2.2"], None);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::ThreadInbox(Page {
            items: vec![thread("3.3")],
            next: None,
        }))),
    );
    // Answers land, then the workspace goes lean.
    reduce(&mut s, Input::SetLean(true));
    assert!(s.referenced.is_empty());
    // Lists keep loading while lean, but no message is asked for.
    let fx = pins_loaded(&mut s, &["1.1", "4.4"]);
    assert_eq!(msg_load_count(&fx), 0);
    let fx = saved_loaded(&mut s, &["2.2", "5.5"], None);
    assert_eq!(msg_load_count(&fx), 0);
    // Leaving lean asks for what the loaded lists show and lack.
    let fx = reduce(&mut s, Input::SetLean(false));
    let ids: Vec<_> = loads(&fx)
        .into_iter()
        .filter_map(|l| match l {
            Load::Message(m) => Some(m),
            _ => None,
        })
        .collect();
    for t in ["1.1", "4.4", "2.2", "5.5", "3.3"] {
        assert!(ids.contains(&mid("c1", t)), "{t} in {ids:?}");
    }
    assert_eq!(ids.len(), 5);
}

#[test]
fn add_bookmark_without_answer_reloads_only_that_conversation() {
    let mut s = state();
    // c1 is loaded, c2 is not; only the call's conversation reloads.
    bookmarks_loaded(&mut s, &["b1"]);
    let call = |c: &str| ProviderCall::AddBookmark {
        conversation: cid(c),
        title: Arc::from("t"),
        link: Arc::from("https://example.com/z"),
    };
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: call("c1"),
            result: Ok(CallOutput::None),
        },
    );
    assert!(matches!(&loads(&fx)[..], [Load::Bookmarks(c)] if *c == cid("c1")));
    // An unloaded conversation is not opened as a side effect.
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: call("c2"),
            result: Ok(CallOutput::None),
        },
    );
    assert!(loads(&fx).is_empty());
}

#[test]
fn message_load_that_changes_nothing_emits_nothing() {
    let mut s = state();
    pins_loaded(&mut s, &["1.1"]);
    saved_loaded(&mut s, &["1.1"], None);
    let answer = |s: &mut WorkspaceState| {
        // Ask again by reloading the list after clearing the copy.
        reduce(s, Input::Loaded(Ok(Loaded::Message(msg("c1", "1.1", "x")))))
    };
    // The first answer is a change (the copy appears).
    let fx = answer(&mut s);
    assert!(has(&fx, Changed::Pins(cid("c1"))));
    assert!(has(&fx, Changed::Saved));
    // An unasked or identical answer repaints nothing.
    let fx = answer(&mut s);
    assert!(fx.is_empty(), "{fx:?}");
    // A refetch of an identical copy repaints nothing either.
    let mut id_fx = reduce(&mut s, Input::Provider(ProviderEvent::SavedChanged));
    id_fx.extend(saved_loaded(&mut s, &["1.1"], None));
    assert!(msg_load_count(&id_fx) == 0);
    assert!(!has(&id_fx, Changed::Saved));
}

#[test]
fn new_copy_keeps_the_optimistic_flag_while_a_write_is_in_flight() {
    let mut s = state();
    pins_loaded(&mut s, &["1.1"]);
    // Ask for the message, then toggle before the answer.
    // (The pin list asked for 1.1 above.)
    reduce(&mut s, set_pinned(mid("c1", "1.1"), false));
    let mut truth = msg("c1", "1.1", "x");
    truth.pinned = true;
    reduce(&mut s, Input::Loaded(Ok(Loaded::Message(truth))));
    // The list no longer shows it, so nothing is kept for it.
    assert!(s.referenced.is_empty());
    // Saved: the optimistic value wins over the provider's old copy.
    saved_loaded(&mut s, &["2.2"], None);
    reduce(
        &mut s,
        Input::SetSaved {
            id: mid("c1", "2.2"),
            saved: true,
        },
    );
    let mut truth = msg("c1", "2.2", "x");
    truth.saved = false;
    reduce(&mut s, Input::Loaded(Ok(Loaded::Message(truth))));
    assert!(s.referenced[&mid("c1", "2.2")].saved);
}

#[test]
fn referenced_copy_is_dropped_when_the_message_loads_into_a_window() {
    let mut s = state();
    pins_loaded(&mut s, &["1.1"]);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Message(msg("c1", "1.1", "x")))),
    );
    assert!(s.referenced.contains_key(&mid("c1", "1.1")));
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.1", "x")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert!(s.referenced.is_empty());
    // And a message answer for a held message is not kept either.
    pins_loaded(&mut s, &["1.1", "1.1"]);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Message(msg("c1", "1.1", "x")))),
    );
    assert!(s.referenced.is_empty());
}

#[test]
fn failed_writes_refetch_only_loaded_lists() {
    let mut s = state();
    let id = mid("c1", "1.1");
    hold(&mut s, &["1.1"]);
    reduce(&mut s, set_pinned(id.clone(), true));
    reduce(
        &mut s,
        Input::SetSaved {
            id: id.clone(),
            saved: true,
        },
    );
    let fx = finish(
        &mut s,
        ProviderCall::SetPinned {
            id: id.clone(),
            pinned: true,
        },
        false,
    );
    assert!(!loads(&fx).iter().any(|l| matches!(l, Load::Pins(_))));
    let fx = finish(&mut s, ProviderCall::SetSaved { id, saved: true }, false);
    assert!(!loads(&fx).iter().any(|l| matches!(l, Load::Saved { .. })));
    let fx = finish(
        &mut s,
        ProviderCall::RemoveBookmark {
            conversation: cid("c1"),
            id: BookmarkId(Arc::from("b1")),
        },
        false,
    );
    assert!(loads(&fx).is_empty());
}

#[test]
fn saved_answers_during_writes_are_dropped_and_read_again() {
    let mut s = state();
    // First page: dropped while a save is in flight, re-read after.
    let fx = reduce(&mut s, Input::OpenSaved);
    assert_eq!(loads(&fx).len(), 1);
    let id = mid("c1", "1.1");
    reduce(
        &mut s,
        Input::SetSaved {
            id: id.clone(),
            saved: true,
        },
    );
    let fx = saved_loaded(&mut s, &["9.9"], None);
    assert!(s.saved.is_none(), "dropped");
    assert!(loads(&fx).is_empty(), "blocked by the write");
    let fx = finish(&mut s, ProviderCall::SetSaved { id, saved: true }, true);
    assert!(matches!(
        loads(&fx).iter().find(|l| matches!(l, Load::Saved { .. })),
        Some(Load::Saved { cursor: None, .. })
    ));
    saved_loaded(&mut s, &["1.1"], Some("c2"));
    // Next page: dropped while saves are in flight, then the first page again.
    let fx = reduce(&mut s, Input::MoreSaved);
    assert_eq!(loads(&fx).len(), 1);
    let id2 = mid("c1", "2.2");
    reduce(
        &mut s,
        Input::SetSaved {
            id: id2.clone(),
            saved: true,
        },
    );
    saved_loaded(&mut s, &["7.7"], None);
    assert!(
        !s.saved
            .as_ref()
            .unwrap()
            .items
            .iter()
            .any(|i| i.message == mid("c1", "7.7"))
    );
    let fx = finish(
        &mut s,
        ProviderCall::SetSaved {
            id: id2,
            saved: true,
        },
        true,
    );
    assert!(
        loads(&fx)
            .iter()
            .any(|l| matches!(l, Load::Saved { cursor: None, .. }))
    );
}

#[test]
fn pins_answer_during_write_is_dropped_and_read_again() {
    let mut s = state();
    reduce(&mut s, Input::OpenPins(cid("c1")));
    let id = mid("c1", "1.1");
    reduce(&mut s, set_pinned(id.clone(), true));
    let fx = pins_loaded(&mut s, &[]);
    assert!(!s.pins.contains_key(&cid("c1")), "dropped");
    assert!(loads(&fx).is_empty());
    let fx = finish(&mut s, ProviderCall::SetPinned { id, pinned: true }, true);
    assert!(matches!(&loads(&fx)[..], [Load::Pins(_)]));
    let fx = pins_loaded(&mut s, &["1.1"]);
    assert!(has(&fx, Changed::Pins(cid("c1"))));
}

#[test]
fn pins_and_bookmarks_loads_coalesce() {
    let mut s = state();
    pins_loaded(&mut s, &[]);
    bookmarks_loaded(&mut s, &[]);
    s.caps.bookmarks = true;
    // Bookmarks: three events while one load is out give one more load.
    let ev = || Input::Provider(ProviderEvent::BookmarksChanged(cid("c1")));
    assert_eq!(loads(&reduce(&mut s, ev())).len(), 1);
    assert!(loads(&reduce(&mut s, ev())).is_empty());
    assert!(loads(&reduce(&mut s, ev())).is_empty());
    let fx = bookmarks_loaded(&mut s, &["b1"]);
    assert_eq!(
        loads(&fx)
            .iter()
            .filter(|l| matches!(l, Load::Bookmarks(_)))
            .count(),
        1
    );
    let fx = bookmarks_loaded(&mut s, &["b1"]);
    assert!(loads(&fx).is_empty());
    // Pins: opening twice before the answer sends one load.
    let mut s = state();
    assert_eq!(loads(&reduce(&mut s, Input::OpenPins(cid("c1")))).len(), 1);
    assert!(loads(&reduce(&mut s, Input::OpenPins(cid("c1")))).is_empty());
}

#[test]
fn bookmark_remove_flight_drops_snapshot_and_rereads() {
    let mut s = state();
    bookmarks_loaded(&mut s, &["b1", "b2"]);
    let rm = |id: &str| Input::RemoveBookmark {
        conversation: cid("c1"),
        id: BookmarkId(Arc::from(id)),
    };
    let rm_call = |id: &str| ProviderCall::RemoveBookmark {
        conversation: cid("c1"),
        id: BookmarkId(Arc::from(id)),
    };
    reduce(&mut s, rm("b1"));
    reduce(&mut s, rm("b2"));
    assert!(s.bookmarks[&cid("c1")].is_empty());
    // A snapshot that predates the removals is dropped.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::BookmarksChanged(cid("c1"))),
    );
    bookmarks_loaded(&mut s, &["b1", "b2"]);
    assert!(s.bookmarks[&cid("c1")].is_empty());
    // First answer fails with one still in flight: no refetch yet.
    assert!(loads(&finish(&mut s, rm_call("b1"), false)).is_empty());
    // The last answer settles: one re-read.
    let fx = finish(&mut s, rm_call("b2"), true);
    assert!(matches!(&loads(&fx)[..], [Load::Bookmarks(_)]));
    bookmarks_loaded(&mut s, &["b1"]);
    assert_eq!(s.bookmarks[&cid("c1")].len(), 1);
}

#[test]
fn referenced_copy_is_dropped_when_an_older_page_joins_the_window() {
    let mut s = state();
    hold(&mut s, &["5.1"]);
    pins_loaded(&mut s, &["1.1"]);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Message(msg("c1", "1.1", "x")))),
    );
    assert!(s.referenced.contains_key(&mid("c1", "1.1")));
    // Not joined (the window's oldest row is not 4.1): the copy stays.
    reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("c1"),
            before: ts("4.1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.1", "x")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert!(s.referenced.contains_key(&mid("c1", "1.1")));
    reduce(
        &mut s,
        Input::OlderLoaded {
            conversation: cid("c1"),
            before: ts("5.1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.1", "x")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    assert!(s.referenced.is_empty(), "held by the window now");
}

fn edit_bookmark_input(id: &str, title: &str, link: &str) -> Input {
    Input::EditBookmark {
        conversation: cid("c1"),
        id: BookmarkId(Arc::from(id)),
        title: Arc::from(title),
        link: Arc::from(link),
    }
}

fn saved_ids(s: &WorkspaceState) -> Vec<MessageId> {
    s.saved
        .as_ref()
        .map(|p| p.items.iter().map(|i| i.message.clone()).collect())
        .unwrap_or_default()
}

fn answer(s: &mut WorkspaceState, f: SavedFilter, items: Vec<SavedItem>) -> Vec<Effect> {
    reduce(
        s,
        Input::Loaded(Ok(Loaded::Saved(f, Page { items, next: None }))),
    )
}

fn done(v: bool) -> SavedChange {
    SavedChange {
        done: Some(v),
        ..SavedChange::default()
    }
}

#[test]
fn bookmark_edit_is_optimistic_and_the_answer_replaces_it() {
    let mut s = state();
    bookmarks_loaded(&mut s, &["b1", "b2"]);
    let fx = reduce(
        &mut s,
        edit_bookmark_input("b1", "New", "https://example.com/new"),
    );
    assert!(has(&fx, Changed::Bookmarks(cid("c1"))));
    let held = &s.bookmarks[&cid("c1")][0];
    assert_eq!(&*held.title, "New");
    assert_eq!(&*held.link, "https://example.com/new");
    assert_eq!(&*s.bookmarks[&cid("c1")][1].title, "b2", "others untouched");
    let call = calls(&fx).remove(0);
    assert!(matches!(call, ProviderCall::EditBookmark { .. }));
    // A snapshot read while the edit is in flight is dropped.
    bookmarks_loaded(&mut s, &["b1", "b2"]);
    assert_eq!(&*s.bookmarks[&cid("c1")][0].title, "New");
    // The provider's answer replaces the entry.
    let mut answer = bookmark("b1");
    answer.title = Arc::from("Server");
    answer.link = Arc::from("https://example.com/new");
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call,
            result: Ok(CallOutput::Bookmark(answer)),
        },
    );
    assert!(has(&fx, Changed::Bookmarks(cid("c1"))));
    assert_eq!(&*s.bookmarks[&cid("c1")][0].title, "Server");
}

#[test]
fn bookmark_edit_failure_rereads_the_list() {
    let mut s = state();
    bookmarks_loaded(&mut s, &["b1"]);
    let fx = reduce(
        &mut s,
        edit_bookmark_input("b1", "New", "https://example.com/new"),
    );
    let call = calls(&fx).remove(0);
    let fx = finish(&mut s, call, false);
    assert!(matches!(&loads(&fx)[..], [Load::Bookmarks(_)]));
}

#[test]
fn bookmark_edit_answer_does_not_resurrect_a_removed_bookmark() {
    let mut s = state();
    bookmarks_loaded(&mut s, &["b1", "b2"]);
    let fx = reduce(
        &mut s,
        edit_bookmark_input("b1", "New", "https://example.com/new"),
    );
    let edit = calls(&fx).remove(0);
    reduce(
        &mut s,
        Input::RemoveBookmark {
            conversation: cid("c1"),
            id: BookmarkId(Arc::from("b1")),
        },
    );
    let mut answer = bookmark("b1");
    answer.title = Arc::from("Server");
    reduce(
        &mut s,
        Input::CallFinished {
            call: edit,
            result: Ok(CallOutput::Bookmark(answer)),
        },
    );
    let ids: Vec<_> = s.bookmarks[&cid("c1")].iter().map(|b| &*b.id.0).collect();
    assert_eq!(ids, ["b2"]);
}

#[test]
fn older_bookmark_edit_answer_does_not_overwrite_a_newer_edit() {
    let mut s = state();
    bookmarks_loaded(&mut s, &["b1"]);
    let first = calls(&reduce(
        &mut s,
        edit_bookmark_input("b1", "One", "https://example.com/1"),
    ))
    .remove(0);
    reduce(
        &mut s,
        edit_bookmark_input("b1", "Two", "https://example.com/2"),
    );
    let mut answer = bookmark("b1");
    answer.title = Arc::from("One");
    answer.link = Arc::from("https://example.com/1");
    reduce(
        &mut s,
        Input::CallFinished {
            call: first,
            result: Ok(CallOutput::Bookmark(answer)),
        },
    );
    assert_eq!(&*s.bookmarks[&cid("c1")][0].title, "Two");
}

#[test]
fn saved_filter_switch_loads_the_new_filter_and_drops_a_stale_page() {
    let mut s = state();
    let fx = reduce(&mut s, Input::OpenSaved);
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::InProgress,
            cursor: None
        }]
    ));
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    // Same filter again: nothing to do.
    assert!(loads(&reduce(&mut s, Input::SavedFilter(SavedFilter::InProgress))).is_empty());
    let fx = reduce(&mut s, Input::SavedFilter(SavedFilter::Completed));
    assert_eq!(s.saved_filter, SavedFilter::Completed);
    assert!(s.saved.is_none(), "the old tab's page is dropped");
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::Completed,
            cursor: None
        }]
    ));
    // Switch again while that load is out: it waits, and its page is ignored.
    let fx = reduce(&mut s, Input::SavedFilter(SavedFilter::Archived));
    assert!(loads(&fx).is_empty());
    let fx = answer(&mut s, SavedFilter::Completed, vec![item_done("2.2")]);
    assert!(s.saved.is_none(), "a page for another filter is ignored");
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::Archived,
            cursor: None
        }]
    ));
    let mut a = item("3.3");
    a.archived = true;
    answer(&mut s, SavedFilter::Archived, vec![a]);
    assert_eq!(saved_ids(&s), vec![mid("c1", "3.3")]);
    // Paging keeps the filter.
    reduce(&mut s, Input::SavedFilter(SavedFilter::InProgress));
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![item("1.1")],
                next: Some(Arc::from("c2")),
            },
        ))),
    );
    let fx = reduce(&mut s, Input::MoreSaved);
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::InProgress,
            cursor: Some(_)
        }]
    ));
}

#[test]
fn update_saved_applies_optimistically_and_leaves_the_tab_when_it_no_longer_fits() {
    let mut s = state();
    reduce(&mut s, Input::OpenSaved);
    answer(
        &mut s,
        SavedFilter::InProgress,
        vec![item("1.1"), item("2.2")],
    );
    let id = mid("c1", "1.1");
    // A due date stays in the tab and is applied.
    let due = SavedChange {
        due: Some(Some(900)),
        ..SavedChange::default()
    };
    let fx = reduce(
        &mut s,
        Input::UpdateSaved {
            id: id.clone(),
            change: due.clone(),
        },
    );
    assert_eq!(s.saved.as_ref().unwrap().items[0].due, Some(900));
    assert!(has(&fx, Changed::Saved));
    assert!(matches!(calls(&fx)[..], [ProviderCall::UpdateSaved { .. }]));
    finish(
        &mut s,
        ProviderCall::UpdateSaved {
            id: id.clone(),
            change: due,
        },
        true,
    );
    // Clearing it.
    let clear = SavedChange {
        due: Some(None),
        ..SavedChange::default()
    };
    reduce(
        &mut s,
        Input::UpdateSaved {
            id: id.clone(),
            change: clear.clone(),
        },
    );
    assert_eq!(s.saved.as_ref().unwrap().items[0].due, None);
    finish(
        &mut s,
        ProviderCall::UpdateSaved {
            id: id.clone(),
            change: clear,
        },
        true,
    );
    // Mark done: it leaves In progress.
    let fx = reduce(
        &mut s,
        Input::UpdateSaved {
            id: id.clone(),
            change: done(true),
        },
    );
    assert_eq!(saved_ids(&s), vec![mid("c1", "2.2")]);
    assert!(has(&fx, Changed::Saved));
    finish(
        &mut s,
        ProviderCall::UpdateSaved {
            id: id.clone(),
            change: done(true),
        },
        true,
    );
    // It shows up under Completed after the switch, from the provider's answer.
    let fx = reduce(&mut s, Input::SavedFilter(SavedFilter::Completed));
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::Completed,
            cursor: None
        }]
    ));
    answer(&mut s, SavedFilter::Completed, vec![item_done("1.1")]);
    assert_eq!(saved_ids(&s), vec![id.clone()]);
    // Reopening it there removes it from Completed.
    reduce(
        &mut s,
        Input::UpdateSaved {
            id: id.clone(),
            change: done(false),
        },
    );
    assert!(saved_ids(&s).is_empty());
    // Archiving from In progress removes it too.
    finish(
        &mut s,
        ProviderCall::UpdateSaved {
            id,
            change: done(false),
        },
        true,
    );
    reduce(&mut s, Input::SavedFilter(SavedFilter::InProgress));
    answer(&mut s, SavedFilter::InProgress, vec![item("5.5")]);
    reduce(
        &mut s,
        Input::UpdateSaved {
            id: mid("c1", "5.5"),
            change: SavedChange {
                archived: Some(true),
                ..SavedChange::default()
            },
        },
    );
    assert!(saved_ids(&s).is_empty());
}

#[test]
fn a_failed_saved_update_reads_the_loaded_list_again() {
    let mut s = state();
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    let id = mid("c1", "1.1");
    reduce(
        &mut s,
        Input::UpdateSaved {
            id: id.clone(),
            change: done(true),
        },
    );
    assert!(saved_ids(&s).is_empty());
    // An answer meanwhile may predate the write: dropped, no load yet.
    let fx = answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    assert!(loads(&fx).is_empty());
    assert!(s.saved.is_some());
    let fx = finish(
        &mut s,
        ProviderCall::UpdateSaved {
            id,
            change: done(true),
        },
        false,
    );
    assert!(matches!(
        loads(&fx).iter().find(|l| matches!(l, Load::Saved { .. })),
        Some(Load::Saved {
            filter: SavedFilter::InProgress,
            cursor: None
        })
    ));
}

#[test]
fn saved_filters_admit_by_state() {
    let mut d = item("1.1");
    d.done = true;
    let mut a = item("1.1");
    a.archived = true;
    a.done = true;
    let open = item("1.1");
    assert!(SavedFilter::InProgress.admits(&open));
    assert!(!SavedFilter::InProgress.admits(&d));
    assert!(SavedFilter::Completed.admits(&d));
    assert!(!SavedFilter::Completed.admits(&a));
    assert!(SavedFilter::Archived.admits(&a));
    assert!(!SavedFilter::Archived.admits(&open));
    let mut x = open.clone();
    SavedChange {
        done: Some(true),
        archived: Some(true),
        due: Some(Some(3)),
    }
    .apply(&mut x);
    assert!(x.done && x.archived && x.due == Some(3));
}

#[test]
fn saving_inserts_into_the_list_only_on_the_in_progress_tab() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, vec![]);
    reduce(&mut s, Input::SavedFilter(SavedFilter::Completed));
    answer(&mut s, SavedFilter::Completed, vec![]);
    reduce(
        &mut s,
        Input::SetSaved {
            id: mid("c1", "1.1"),
            saved: true,
        },
    );
    assert!(saved_ids(&s).is_empty());
}

fn fresh() -> WorkspaceState {
    let mut s = state();
    s.saved_filter = SavedFilter::default();
    s
}

#[test]
fn the_default_saved_filter_is_active_and_admits_open_and_done_not_archived() {
    assert_eq!(SavedFilter::default(), SavedFilter::Active);
    let mut a = item("1.1");
    a.archived = true;
    assert!(SavedFilter::Active.admits(&item("1.1")));
    assert!(SavedFilter::Active.admits(&item_done("1.1")));
    assert!(!SavedFilter::Active.admits(&a));
    let mut s = fresh();
    let fx = reduce(&mut s, Input::OpenSaved);
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::Active,
            cursor: None
        }]
    ));
}

#[test]
fn a_late_more_page_from_an_older_visit_to_the_same_filter_is_dropped() {
    let mut s = state();
    reduce(&mut s, Input::OpenSaved);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![item("1.1")],
                next: Some(Arc::from("c2")),
            },
        ))),
    );
    let fx = reduce(&mut s, Input::MoreSaved);
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            cursor: Some(_),
            ..
        }]
    ));
    reduce(&mut s, Input::SavedFilter(SavedFilter::Completed));
    reduce(&mut s, Input::SavedFilter(SavedFilter::InProgress));
    // The More answer of the first visit arrives now.
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Saved(
            SavedFilter::InProgress,
            Page {
                items: vec![item("9.9")],
                next: None,
            },
        ))),
    );
    assert!(s.saved.is_none(), "the old visit's page is not merged");
    assert!(matches!(
        loads(&fx)[..],
        [Load::Saved {
            filter: SavedFilter::InProgress,
            cursor: None
        }]
    ));
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    assert_eq!(saved_ids(&s), vec![mid("c1", "1.1")]);
}

#[test]
fn update_saved_is_refused_without_the_capabilities() {
    let archive = SavedChange {
        archived: Some(true),
        ..SavedChange::default()
    };
    // No saved_archive: an archive change is refused, a done change goes on.
    let mut s = state();
    s.caps.saved_archive = false;
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    let fx = reduce(
        &mut s,
        Input::UpdateSaved {
            id: mid("c1", "1.1"),
            change: archive.clone(),
        },
    );
    assert!(calls(&fx).is_empty());
    assert_eq!(saved_ids(&s), vec![mid("c1", "1.1")]);
    let fx = reduce(
        &mut s,
        Input::UpdateSaved {
            id: mid("c1", "1.1"),
            change: due_only(),
        },
    );
    assert!(matches!(calls(&fx)[..], [ProviderCall::UpdateSaved { .. }]));
    // No saved_manage: nothing at all.
    let mut s = state();
    s.caps.saved_manage = false;
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, vec![item("1.1")]);
    let fx = reduce(
        &mut s,
        Input::UpdateSaved {
            id: mid("c1", "1.1"),
            change: due_only(),
        },
    );
    assert!(calls(&fx).is_empty());
    assert!(!has(&fx, Changed::Saved));
    assert_eq!(s.saved.as_ref().unwrap().items[0].due, None);
}

fn due_only() -> SavedChange {
    SavedChange {
        due: Some(Some(900)),
        ..SavedChange::default()
    }
}

// ---- marks after a change elsewhere ------------------------------------

/// The Active tab (the default), Later never opened, `ids` on screen and saved.
fn marked(ids: &[&str]) -> WorkspaceState {
    let mut s = state();
    s.caps.saved = true;
    s.saved_filter = SavedFilter::Active;
    let messages = ids
        .iter()
        .map(|t| {
            let mut m = msg("c1", t, "hi");
            m.saved = true;
            m
        })
        .collect();
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
    s
}

fn changed_elsewhere(s: &mut WorkspaceState) -> Vec<Effect> {
    reduce(s, Input::Provider(ProviderEvent::SavedChanged))
}

fn tab_page(
    s: &mut WorkspaceState,
    filter: SavedFilter,
    ids: &[&str],
    next: Option<&str>,
) -> Vec<Effect> {
    let page = Page {
        items: ids.iter().map(|t| item(t)).collect(),
        next: next.map(Arc::from),
    };
    reduce(s, Input::Loaded(Ok(Loaded::Saved(filter, page))))
}

fn active(s: &mut WorkspaceState, ids: &[&str], next: Option<&str>) -> Vec<Effect> {
    tab_page(s, SavedFilter::Active, ids, next)
}

/// The cursors of the list reads in `fx`; no message is ever asked for.
fn list_reads(fx: &[Effect]) -> Vec<Option<Arc<str>>> {
    assert_eq!(msg_load_count(fx), 0, "{fx:?}");
    loads(fx)
        .iter()
        .filter_map(|l| match l {
            Load::Saved { cursor, .. } => Some(cursor.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_unmarked_read_holds_no_list_and_asks_for_no_message() {
    let mut s = marked(&["1.1"]);
    assert_eq!(list_reads(&changed_elsewhere(&mut s)), [None]);
    active(&mut s, &["9.9"], None);
    archived(&mut s, &[], None);
    assert!(!held(&s, "1.1").saved);
    assert!(s.saved.is_none());
}

#[test]
fn pages_are_followed_only_until_every_mark_is_found() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    assert!(list_reads(&active(&mut s, &["1.1"], Some("p2"))).is_empty());
    changed_elsewhere(&mut s);
    let fx = active(&mut s, &["9.9"], Some("p2"));
    assert_eq!(list_reads(&fx), [Some(Arc::from("p2"))]);
    assert!(list_reads(&active(&mut s, &["1.1"], Some("p3"))).is_empty());
    assert!(held(&s, "1.1").saved);
}

#[test]
fn a_mark_goes_only_when_the_list_was_read_to_its_end() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    active(&mut s, &["9.9"], Some("p2"));
    assert!(held(&s, "1.1").saved);
    active(&mut s, &["8.8"], None);
    archived(&mut s, &[], None);
    assert!(!held(&s, "1.1").saved);
}

#[test]
fn five_pages_are_the_most_and_leave_the_mark() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    for _ in 0..4 {
        assert_eq!(list_reads(&active(&mut s, &[], Some("n"))).len(), 1);
    }
    assert!(list_reads(&active(&mut s, &[], Some("n"))).is_empty());
    assert!(held(&s, "1.1").saved);
}

#[test]
fn a_failed_later_page_unmarks_nothing() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    active(&mut s, &[], Some("p2"));
    reduce(
        &mut s,
        Input::Loaded(Err((
            Load::Saved {
                filter: SavedFilter::Active,
                cursor: Some(Arc::from("p2")),
            },
            ProviderError::Network("down".into()),
        ))),
    );
    assert!(held(&s, "1.1").saved);
}

#[test]
fn a_save_made_here_during_the_read_wins() {
    for saved in [true, false] {
        let mut s = marked(&["1.1"]);
        changed_elsewhere(&mut s);
        let id = mid("c1", "1.1");
        reduce(
            &mut s,
            Input::SetSaved {
                id: id.clone(),
                saved,
            },
        );
        finish(&mut s, ProviderCall::SetSaved { id, saved }, true);
        // The older list says the opposite; it is dropped and read again.
        let older: &[&str] = if saved { &[] } else { &["1.1"] };
        assert_eq!(list_reads(&active(&mut s, older, None)), [None]);
        assert_eq!(held(&s, "1.1").saved, saved);
    }
}

#[test]
fn events_during_a_read_cause_one_follow_up() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    for _ in 0..3 {
        assert!(list_reads(&changed_elsewhere(&mut s)).is_empty());
    }
    assert_eq!(list_reads(&active(&mut s, &[], None)), [None]);
    active(&mut s, &[], None);
    assert!(list_reads(&archived(&mut s, &[], None)).is_empty());
    assert!(!held(&s, "1.1").saved);
}

#[test]
fn other_later_tabs_take_no_mark_away() {
    for filter in [
        SavedFilter::InProgress,
        SavedFilter::Completed,
        SavedFilter::Archived,
    ] {
        let mut s = marked(&["1.1"]);
        reduce(&mut s, Input::SavedFilter(filter));
        tab_page(&mut s, filter, &[], None);
        changed_elsewhere(&mut s);
        tab_page(&mut s, filter, &[], None);
        assert!(held(&s, "1.1").saved, "{filter:?}");
    }
}

#[test]
fn opening_later_during_a_marks_read_still_loads_the_list() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    reduce(&mut s, Input::OpenSaved);
    active(&mut s, &["1.1"], None);
    assert!(s.saved.is_some());
}

fn archived(s: &mut WorkspaceState, ids: &[&str], next: Option<&str>) -> Vec<Effect> {
    tab_page(s, SavedFilter::Archived, ids, next)
}

/// Which lists `fx` reads.
fn read_tabs(fx: &[Effect]) -> Vec<SavedFilter> {
    loads(fx)
        .iter()
        .filter_map(|l| match l {
            Load::Saved { filter, .. } => Some(*filter),
            _ => None,
        })
        .collect()
}

fn read_fails(s: &mut WorkspaceState, filter: SavedFilter) -> Vec<Effect> {
    reduce(
        s,
        Input::Loaded(Err((
            Load::Saved {
                filter,
                cursor: None,
            },
            ProviderError::Network("down".into()),
        ))),
    )
}

#[test]
fn an_archived_save_keeps_its_mark_and_adds_none() {
    let mut s = marked(&["1.1"]);
    let other = msg("c1", "2.2", "hi");
    reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(other)));
    changed_elsewhere(&mut s);
    let fx = active(&mut s, &[], None);
    assert_eq!(read_tabs(&fx), [SavedFilter::Archived]);
    assert!(held(&s, "1.1").saved, "not before the second list");
    assert!(list_reads(&archived(&mut s, &["1.1", "2.2"], None)).is_empty());
    assert!(held(&s, "1.1").saved);
    assert!(!held(&s, "2.2").saved);
    assert!(s.saved.is_none());
}

#[test]
fn a_save_in_neither_list_loses_its_mark() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    active(&mut s, &[], None);
    archived(&mut s, &["9.9"], None);
    assert!(!held(&s, "1.1").saved);
}

#[test]
fn a_failed_archived_read_unmarks_nothing() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    active(&mut s, &[], None);
    assert!(list_reads(&read_fails(&mut s, SavedFilter::Archived)).is_empty());
    assert!(held(&s, "1.1").saved);
}

#[test]
fn five_pages_cover_both_lists_together() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    active(&mut s, &[], Some("a2"));
    active(&mut s, &[], Some("a3"));
    assert_eq!(
        read_tabs(&active(&mut s, &[], None)),
        [SavedFilter::Archived]
    );
    assert_eq!(list_reads(&archived(&mut s, &[], Some("z2"))).len(), 1);
    assert!(list_reads(&archived(&mut s, &[], Some("z3"))).is_empty());
    assert!(held(&s, "1.1").saved);
}

#[test]
fn nothing_missing_reads_one_list_only() {
    let mut s = marked(&["1.1"]);
    assert_eq!(list_reads(&changed_elsewhere(&mut s)), [None]);
    assert!(list_reads(&active(&mut s, &["1.1"], None)).is_empty());
}

#[test]
fn the_archived_read_never_reaches_the_later_view() {
    for tab in [SavedFilter::Completed, SavedFilter::Archived] {
        let mut s = marked(&["1.1"]);
        reduce(&mut s, Input::OpenSaved);
        changed_elsewhere(&mut s);
        active(&mut s, &[], None);
        active(&mut s, &["9.9"], None);
        let shown = s.saved.clone();
        reduce(&mut s, Input::SavedFilter(tab));
        // The answer to the read made for the marks, after the switch.
        let fx = archived(&mut s, &["1.1"], None);
        assert!(s.saved.is_none(), "{tab:?} {shown:?}");
        assert_eq!(read_tabs(&fx), [tab]);
    }
    let mut s = marked(&["1.1"]);
    reduce(&mut s, Input::OpenSaved);
    active(&mut s, &["9.9"], None);
    let shown = s.saved.clone();
    archived(&mut s, &["1.1"], None);
    assert_eq!(s.saved, shown);
}

#[test]
fn more_saved_during_a_save_drops_the_older_page() {
    let mut s = marked(&["1.1"]);
    reduce(&mut s, Input::OpenSaved);
    active(&mut s, &["1.1"], Some("p2"));
    let id = mid("c1", "1.1");
    reduce(
        &mut s,
        Input::SetSaved {
            id: id.clone(),
            saved: false,
        },
    );
    reduce(&mut s, Input::MoreSaved);
    finish(&mut s, ProviderCall::SetSaved { id, saved: false }, true);
    assert_eq!(list_reads(&active(&mut s, &["1.1"], None)), [None]);
    assert!(!held(&s, "1.1").saved);
}

#[test]
fn an_event_during_a_failed_read_is_still_read_once() {
    let mut s = marked(&["1.1"]);
    changed_elsewhere(&mut s);
    changed_elsewhere(&mut s);
    changed_elsewhere(&mut s);
    assert_eq!(list_reads(&read_fails(&mut s, SavedFilter::Active)), [None]);
    assert!(list_reads(&read_fails(&mut s, SavedFilter::Active)).is_empty());
}

// ---- a refused saved write is undone ---------------------------------------

fn update(s: &mut WorkspaceState, t: &str, change: SavedChange) -> ProviderCall {
    let id = mid("c1", t);
    reduce(
        s,
        Input::UpdateSaved {
            id: id.clone(),
            change: change.clone(),
        },
    );
    ProviderCall::UpdateSaved { id, change }
}

fn save(s: &mut WorkspaceState, t: &str, saved: bool) -> ProviderCall {
    let id = mid("c1", t);
    reduce(
        s,
        Input::SetSaved {
            id: id.clone(),
            saved,
        },
    );
    ProviderCall::SetSaved { id, saved }
}

fn items(s: &WorkspaceState) -> Vec<SavedItem> {
    s.saved.as_ref().expect("list").items.clone()
}

fn open_with(filter: SavedFilter, list: Vec<SavedItem>) -> WorkspaceState {
    let mut s = state();
    s.saved_filter = filter;
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, filter, list);
    s
}

#[test]
fn a_refused_update_puts_the_item_back_where_it_was_without_a_read() {
    let before = vec![item("1.1"), item("2.2"), item("3.3")];
    let mut s = open_with(SavedFilter::InProgress, before.clone());
    let call = update(&mut s, "2.2", done(true));
    assert_eq!(saved_ids(&s), vec![mid("c1", "1.1"), mid("c1", "3.3")]);
    let fx = finish(&mut s, call, false);
    assert_eq!(items(&s), before);
    assert!(has(&fx, Changed::Saved));
    // Offline: the read that follows fails too and changes nothing.
    reduce(
        &mut s,
        Input::Loaded(Err((
            Load::Saved {
                filter: SavedFilter::InProgress,
                cursor: None,
            },
            ProviderError::Network("x".into()),
        ))),
    );
    assert_eq!(items(&s), before);
}

#[test]
fn refusing_the_first_of_two_changes_keeps_the_second() {
    let mut s = open_with(SavedFilter::Active, vec![item("1.1")]);
    let first = update(&mut s, "1.1", done(true));
    let second = update(&mut s, "1.1", due_only());
    finish(&mut s, first, false);
    assert_eq!(
        items(&s),
        vec![SavedItem {
            due: Some(900),
            ..item("1.1")
        }]
    );
    finish(&mut s, second, true);
    assert_eq!(items(&s)[0].due, Some(900));
}

#[test]
fn refusing_the_second_of_two_changes_keeps_the_first() {
    for first_answered in [false, true] {
        let mut s = open_with(SavedFilter::Active, vec![item("1.1")]);
        let first = update(&mut s, "1.1", done(true));
        let second = update(&mut s, "1.1", due_only());
        if first_answered {
            finish(&mut s, first, true);
        }
        finish(&mut s, second, false);
        assert_eq!(items(&s), vec![item_done("1.1")], "{first_answered}");
    }
}

#[test]
fn a_refused_update_does_not_bring_back_an_item_removed_since() {
    let mut s = open_with(SavedFilter::InProgress, vec![item("1.1")]);
    let change = update(&mut s, "1.1", due_only());
    let remove = save(&mut s, "1.1", false);
    finish(&mut s, change, false);
    assert!(saved_ids(&s).is_empty());
    finish(&mut s, remove, true);
    assert!(saved_ids(&s).is_empty());
}

#[test]
fn a_refused_remove_puts_the_item_and_its_mark_back_without_a_read() {
    let before = vec![item("1.1"), item("2.2")];
    let mut s = state();
    hold(&mut s, &["1.1", "2.2"]);
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, before.clone());
    let call = save(&mut s, "1.1", false);
    assert!(!held(&s, "1.1").saved);
    finish(&mut s, call, false);
    assert_eq!(items(&s), before);
    assert!(held(&s, "1.1").saved);
}

#[test]
fn a_refused_save_takes_the_item_and_its_mark_away_without_a_read() {
    let mut s = state();
    hold(&mut s, &["1.1"]);
    reduce(&mut s, Input::OpenSaved);
    answer(&mut s, SavedFilter::InProgress, vec![]);
    let call = save(&mut s, "1.1", true);
    assert_eq!(saved_ids(&s).len(), 1);
    finish(&mut s, call, false);
    assert!(saved_ids(&s).is_empty());
    assert!(!held(&s, "1.1").saved);
}
