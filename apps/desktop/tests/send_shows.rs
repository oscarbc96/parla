//! Sending from the composer draws the new message in the timeline and
//! scrolls to it, even when the user had scrolled up.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Message, MessageId, MessageTs};
use gpui::{
    Entity, Focusable as _, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext,
    VisualTestContext, point, px,
};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn frames(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn history(n: usize) -> Vec<Message> {
    (0..n)
        .map(|i| {
            let mut m = Message::new(
                MessageId {
                    conversation: cid("C1"),
                    ts: MessageTs(Arc::from(format!("{}.000100", 1_700_000_000 + i * 60))),
                },
                Some(uid("u2")),
                Arc::from(format!("History message {i}")),
            );
            m.plain = m.text.clone();
            m
        })
        .collect()
}

async fn start(
    cx: &mut TestAppContext,
    messages: usize,
) -> (Entity<RootView>, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    std::mem::forget(dir);
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ada"));
    p.add_messages(&cid("C1"), history(messages));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    frames(cx);
    (view, cx)
}

fn send(view: &Entity<RootView>, cx: &mut VisualTestContext, text: &str) {
    let composer = view.read_with(cx, |v, _| v.composer().cloned().expect("composer"));
    cx.update(|window, cx| {
        let h = composer.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    });
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    frames(cx);
}

#[gpui::test]
async fn a_sent_message_is_drawn_in_the_timeline(cx: &mut TestAppContext) {
    let (view, cx) = start(cx, 0).await;
    let timeline = view.read_with(cx, |v, _| v.timeline().cloned().expect("timeline"));
    let before = timeline.read_with(cx, |t, _| t.leads().len());
    send(&view, cx, "hello there");
    let after = timeline.read_with(cx, |t, _| t.leads().len());
    assert_eq!(after, before + 1, "the sent message is a new row");
}

#[gpui::test]
async fn sending_scrolls_back_down_after_scrolling_up(cx: &mut TestAppContext) {
    let (view, cx) = start(cx, 80).await;
    let timeline = view.read_with(cx, |v, _| v.timeline().cloned().expect("timeline"));
    assert!(
        timeline.read_with(cx, |t, _| t.is_at_bottom()),
        "opens at the newest"
    );
    // Scroll up a little, the way reading back a few messages does.
    let b = cx
        .debug_bounds("timeline")
        .or_else(|| cx.debug_bounds("message-avatar"));
    let at = b.map_or(point(px(700.0), px(300.0)), |b| b.center());
    for _ in 0..3 {
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.0), px(400.0))),
            source: ScrollSource::Pointer,
            ..Default::default()
        });
    }
    frames(cx);
    assert!(
        !timeline.read_with(cx, |t, _| t.is_at_bottom()),
        "the wheel moved the list off the bottom"
    );
    send(&view, cx, "my reply");
    assert!(
        timeline.read_with(cx, |t, _| t.is_at_bottom()),
        "sending brings the list back to the newest message"
    );
}

/// The window on #general with one message of the user's own, on a provider
/// that lets them edit it.
async fn start_editable(
    cx: &mut TestAppContext,
) -> (Entity<RootView>, Arc<FakeProvider>, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    std::mem::forget(dir);
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(domain::Capabilities {
            edit: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let mut m = Message::new(
        MessageId {
            conversation: cid("C1"),
            ts: MessageTs(Arc::from("1700000000.000100")),
        },
        Some(uid("u1")),
        Arc::from("hello there"),
    );
    m.plain = m.text.clone();
    p.add_messages(&cid("C1"), vec![m]);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    frames(cx);
    (view, p, cx)
}

/// Up on an empty composer opens the user's last message for editing in its
/// row (the board's inline editor, marked "Editing"); Enter saves the new
/// text, and Escape leaves the message as it was.
#[gpui::test]
async fn up_edits_the_last_message_in_place(cx: &mut TestAppContext) {
    let (view, p, cx) = start_editable(cx).await;
    let composer = view.read_with(cx, |v, _| v.composer().cloned().expect("composer"));
    let timeline = view.read_with(cx, |v, _| v.timeline().cloned().expect("timeline"));
    cx.update(|window, cx| {
        let h = composer.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    });
    cx.simulate_keystrokes("up");
    frames(cx);
    let editor = timeline
        .read_with(cx, |t, _| t.inline_editor().cloned())
        .expect("the editor opens in the row");
    assert!(cx.debug_bounds("inline-editor").is_some());
    assert!(cx.debug_bounds("message-editing-chip").is_some());
    assert_eq!(
        editor.read_with(cx, |e, cx| e.text(cx).to_string()),
        "hello there"
    );
    assert!(
        composer.read_with(cx, |c, _| c.editing().is_none()),
        "not in the composer"
    );
    // An "e" is typed, not taken as the timeline's Edit key, and Enter
    // saves rather than opening the message's actions.
    cx.simulate_input(" edited again");
    assert_eq!(
        editor.read_with(cx, |e, cx| e.text(cx).to_string()),
        "hello there edited again",
        "typing goes to the editor"
    );
    cx.simulate_keystrokes("enter");
    frames(cx);
    assert!(
        timeline.read_with(cx, |t, _| t.inline_editor().is_none()),
        "closed"
    );
    let edits: Vec<String> = p
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            domain::test_support::Call::Edit { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        edits,
        ["hello there edited again"],
        "Enter saves the new text"
    );

    // Escape leaves it alone.
    cx.update(|window, cx| {
        let h = composer.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    });
    cx.simulate_keystrokes("up");
    frames(cx);
    assert!(timeline.read_with(cx, |t, _| t.inline_editor().is_some()));
    cx.simulate_input(" not kept");
    cx.simulate_keystrokes("escape");
    frames(cx);
    assert!(timeline.read_with(cx, |t, _| t.inline_editor().is_none()));
    let edits = p
        .calls()
        .into_iter()
        .filter(|c| matches!(c, domain::test_support::Call::Edit { .. }))
        .count();
    assert_eq!(edits, 1, "Escape sends nothing");
    assert!(cx.debug_bounds("message-editing-chip").is_none());
}

/// After switching conversations in the main window, Enter sends to the
/// conversation on screen, not to the first one the pane was opened on
/// (the pane and its composer are reused across switches).
#[gpui::test]
async fn sending_after_a_switch_goes_to_the_conversation_on_screen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    std::mem::forget(dir);
    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    p.push_event(domain::ProviderEvent::Connected { reconnect: false });
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p.clone()));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    frames(cx);
    session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    frames(cx);
    send(&view, cx, "for random");
    session.read_with(cx, |s, _| {
        let mine = |c: &str| {
            s.state()
                .windows
                .get(&cid(c))
                .is_some_and(|w| w.messages().iter().any(|m| &*m.text == "for random"))
        };
        assert!(!mine("C1"), "nothing lands in #general");
        assert!(mine("C2"), "the message shows in #random");
    });
    let sends: Vec<_> = p
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            domain::test_support::Call::Send { conversation, .. } => Some(conversation),
            _ => None,
        })
        .collect();
    assert_eq!(
        sends,
        vec![cid("C2")],
        "the message goes to #random, on screen"
    );
}
