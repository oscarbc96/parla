//! Editing, deleting and reacting from the browser: each goes through the
//! reducer and makes exactly one provider call; a failure tells the person
//! and a failed reaction is put back.

use std::sync::Arc;

use components::{TimelineSource, Toasts};
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, mid, msg, uid};
use domain::{Capabilities, ChatProvider, EmojiRef, Message, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla_web::WebSession;

fn thumbs() -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from("+1"),
        unicode: Some(Arc::from("\u{1F44D}")),
        skin_tone: None,
    }
}

fn fake(caps: Capabilities) -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(caps);
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    p.add_messages(
        &cid("c1"),
        vec![
            Message::new(mid("c1", "1.000001"), Some(uid("u1")), Arc::from("mine")),
            msg("c1", "2.000001", "theirs"),
        ],
    );
    Arc::new(p)
}

fn on() -> Capabilities {
    Capabilities {
        edit: true,
        delete: true,
        ..Capabilities::default()
    }
}

fn session(cx: &mut TestAppContext, fake: &Arc<FakeProvider>) -> Entity<WebSession> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p: Arc<dyn ChatProvider> = fake.clone();
    let s = cx.new(|cx| WebSession::start(p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn open(cx: &mut TestAppContext, s: &Entity<WebSession>) {
    s.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
}

fn toasts(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        Toasts::target(cx)
            .map(|t| {
                t.read(cx)
                    .visible()
                    .iter()
                    .map(|s| s.title.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn texts(s: &Entity<WebSession>, cx: &TestAppContext) -> Vec<String> {
    s.read_with(cx, |s, _| {
        s.state().windows[&cid("c1")]
            .messages()
            .iter()
            .map(|m| m.text.to_string())
            .collect()
    })
}

fn reactions(s: &Entity<WebSession>, cx: &TestAppContext) -> Vec<(String, u32, bool)> {
    s.read_with(cx, |s, _| {
        s.state().windows[&cid("c1")]
            .messages()
            .iter()
            .find(|m| m.id == mid("c1", "1.000001"))
            .map(|m| {
                m.reactions
                    .iter()
                    .map(|r| (r.emoji.shortcode.to_string(), r.count, r.me))
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
fn an_edit_makes_one_provider_call(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    s.update(cx, |s, cx| {
        TimelineSource::edit(s, mid("c1", "1.000001"), "fixed".into(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        f.calls()
            .iter()
            .filter(|c| matches!(c, Call::Edit { .. }))
            .count(),
        1
    );
    assert!(f.calls().contains(&Call::Edit {
        id: mid("c1", "1.000001"),
        text: "fixed".into()
    }));
    assert!(toasts(cx).is_empty());
}

#[gpui::test]
fn a_failed_edit_says_so_and_leaves_the_message(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    f.fail_next(Op::Edit, ProviderError::Network("down".into()));
    s.update(cx, |s, cx| {
        TimelineSource::edit(s, mid("c1", "1.000001"), "fixed".into(), cx)
    });
    cx.run_until_parked();
    assert!(!f.calls().iter().any(|c| matches!(c, Call::Edit { .. })));
    assert_eq!(toasts(cx).len(), 1);
    assert_eq!(
        texts(&s, cx),
        vec!["mine".to_string(), "theirs".to_string()]
    );
}

#[gpui::test]
fn a_delete_makes_one_provider_call(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    s.update(cx, |s, cx| {
        TimelineSource::delete(s, mid("c1", "1.000001"), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        f.calls()
            .iter()
            .filter(|c| matches!(c, Call::Delete(_)))
            .count(),
        1
    );
    assert!(toasts(cx).is_empty());
}

#[gpui::test]
fn a_failed_delete_says_so(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    f.fail_next(Op::Delete, ProviderError::Network("down".into()));
    s.update(cx, |s, cx| {
        TimelineSource::delete(s, mid("c1", "1.000001"), cx)
    });
    cx.run_until_parked();
    assert!(!f.calls().iter().any(|c| matches!(c, Call::Delete(_))));
    assert_eq!(toasts(cx).len(), 1);
    // The message is still there, untouched.
    assert_eq!(
        texts(&s, cx),
        vec!["mine".to_string(), "theirs".to_string()]
    );
}

#[gpui::test]
fn edit_and_delete_off_make_no_call(cx: &mut TestAppContext) {
    let f = fake(Capabilities::default());
    let s = session(cx, &f);
    open(cx, &s);
    let before = f.request_count();
    s.update(cx, |s, cx| {
        TimelineSource::edit(s, mid("c1", "1.000001"), "x".into(), cx);
        TimelineSource::delete(s, mid("c1", "1.000001"), cx);
    });
    cx.run_until_parked();
    assert_eq!(f.request_count(), before);
    assert!(f.calls().is_empty());
}

#[gpui::test]
fn a_reaction_is_added_then_removed_with_one_call_each(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), true, cx)
    });
    cx.run_until_parked();
    assert_eq!(reactions(&s, cx), vec![("+1".into(), 1, true)]);
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), false, cx)
    });
    cx.run_until_parked();
    assert!(reactions(&s, cx).is_empty());
    let calls: Vec<_> = f
        .calls()
        .into_iter()
        .filter(|c| matches!(c, Call::React { .. }))
        .collect();
    assert_eq!(
        calls,
        vec![
            Call::React {
                id: mid("c1", "1.000001"),
                emoji: thumbs(),
                add: true
            },
            Call::React {
                id: mid("c1", "1.000001"),
                emoji: thumbs(),
                add: false
            },
        ]
    );
}

#[gpui::test]
fn a_failed_reaction_is_rolled_back(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    f.fail_next(Op::React, ProviderError::Network("down".into()));
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), true, cx)
    });
    cx.run_until_parked();
    assert!(reactions(&s, cx).is_empty());
    assert!(!f.calls().iter().any(|c| matches!(c, Call::React { .. })));
}

#[gpui::test]
fn a_failed_reaction_removal_comes_back(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), true, cx)
    });
    cx.run_until_parked();
    f.fail_next(Op::React, ProviderError::Network("down".into()));
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), false, cx)
    });
    cx.run_until_parked();
    assert_eq!(reactions(&s, cx), vec![("+1".into(), 1, true)]);
}

#[gpui::test]
fn a_reaction_racing_its_own_echo_counts_once(cx: &mut TestAppContext) {
    let f = fake(on());
    let s = session(cx, &f);
    open(cx, &s);
    s.update(cx, |s, cx| {
        TimelineSource::react(s, mid("c1", "1.000001"), thumbs(), true, cx)
    });
    // The realtime echo of the same reaction lands before the call returns.
    f.push_event(ProviderEvent::ReactionChanged {
        id: mid("c1", "1.000001"),
        emoji: thumbs(),
        user: uid("u1"),
        added: true,
    });
    cx.run_until_parked();
    assert_eq!(reactions(&s, cx), vec![("+1".into(), 1, true)]);
    // The other message was never touched.
    let other = s.read_with(cx, |s, _| {
        s.state().windows[&cid("c1")].messages()[1].reactions.len()
    });
    assert_eq!(other, 0);
}

// ---- the window: the delete asks first --------------------------------

mod window {
    use super::*;
    use components::DeleteMessage;
    use gpui::{Focusable as _, VisualTestContext};
    use parla_web::{Route, Shell};

    fn rig(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext, Arc<FakeProvider>) {
        let f = fake(on());
        let s = session(cx, &f);
        let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx));
        shell.update(cx, |s, cx| {
            s.set_route(
                &Route::Conversation {
                    ws: "w1".into(),
                    conv: "c1".into(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        (shell, cx, f)
    }

    fn ask_delete(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
        let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
        let h = t.read_with(cx, |t, cx| t.focus_handle(cx));
        cx.update(|w, cx| w.focus(&h, cx));
        t.update(cx, |t, cx| t.select(Some(mid("c1", "1.000001")), cx));
        cx.dispatch_action(DeleteMessage);
        cx.run_until_parked();
    }

    fn deletes(f: &FakeProvider) -> usize {
        f.calls()
            .iter()
            .filter(|c| matches!(c, Call::Delete(_)))
            .count()
    }

    #[gpui::test]
    fn delete_asks_before_it_deletes(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        ask_delete(&shell, cx);
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
        assert_eq!(deletes(&f), 0);
        let d = shell.read_with(cx, |s, _| s.delete_dialog().cloned().unwrap());
        d.update(cx, |_, cx| cx.emit(components::ConfirmEvent::Confirm));
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_none()));
        assert_eq!(deletes(&f), 1);
    }

    #[gpui::test]
    fn escape_cancels_the_delete(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        ask_delete(&shell, cx);
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_none()));
        assert_eq!(deletes(&f), 0);
        let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
        assert!(t.read_with(cx, |t, _| t.pending_delete().is_none()));
    }

    fn focus_composer(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
        let c = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
        let h = c.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|w, cx| w.focus(&h, cx));
    }

    fn edits(f: &FakeProvider) -> Vec<(domain::MessageId, String)> {
        f.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Edit { id, text } => Some((id, text)),
                _ => None,
            })
            .collect()
    }

    #[gpui::test]
    fn up_in_the_empty_composer_edits_the_last_message_in_the_composer(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        focus_composer(&shell, cx);
        cx.simulate_keystrokes("up");
        cx.run_until_parked();
        let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
        let c = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
        assert!(t.read_with(cx, |t, _| t.inline_editor().is_none()));
        assert!(c.read_with(cx, |c, _| c.editing().is_some()));
        // The row is marked while the composer edits it.
        assert!(cx.debug_bounds("message-editing-chip").is_some());
        assert!(cx.debug_bounds("composer-edit-strip").is_some());
        cx.simulate_input("!");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            edits(&f),
            vec![(mid("c1", "1.000001"), "mine!".to_string())]
        );
        assert!(c.read_with(cx, |c, _| c.editing().is_none()));
        assert!(cx.debug_bounds("message-editing-chip").is_none());
    }

    #[gpui::test]
    fn an_edit_request_loads_the_composer_and_save_edits_that_message(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
        t.update(cx, |_, cx| {
            cx.emit(components::TimelineEvent::EditRequested {
                id: mid("c1", "1.000001"),
                text: "mine".into(),
            })
        });
        cx.run_until_parked();
        let c = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
        assert_eq!(
            c.read_with(cx, |c, _| c.editing().cloned()),
            Some(mid("c1", "1.000001"))
        );
        assert!(cx.debug_bounds("message-editing-chip").is_some());
        cx.simulate_input(" now");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(
            edits(&f),
            vec![(mid("c1", "1.000001"), "mine now".to_string())]
        );
        assert!(c.read_with(cx, |c, _| c.editing().is_none()));
    }

    #[gpui::test]
    fn escape_in_the_composer_edit_edits_nothing(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
        t.update(cx, |_, cx| {
            cx.emit(components::TimelineEvent::EditRequested {
                id: mid("c1", "1.000001"),
                text: "mine".into(),
            })
        });
        cx.run_until_parked();
        cx.simulate_input("x");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(edits(&f).is_empty());
        let c = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
        assert!(c.read_with(cx, |c, _| c.editing().is_none()));
        assert!(cx.debug_bounds("message-editing-chip").is_none());
    }

    #[gpui::test]
    fn changing_conversation_closes_the_delete_dialog(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        ask_delete(&shell, cx);
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
        let session = shell.read_with(cx, |s, _| s.session().clone());
        session.update(cx, |s, cx| s.open(cid("c2"), cx));
        cx.run_until_parked();
        assert_eq!(
            shell.read_with(cx, |s, _| s.conversation().cloned()),
            Some(cid("c2"))
        );
        assert!(shell.read_with(cx, |s, _| s.delete_dialog().is_none()));
        assert_eq!(deletes(&f), 0);
    }

    #[gpui::test]
    fn changing_conversation_mid_edit_releases_the_old_timeline(cx: &mut TestAppContext) {
        let (shell, cx, f) = rig(cx);
        let old = {
            let t = shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
            t.update(cx, |_, cx| {
                cx.emit(components::TimelineEvent::EditRequested {
                    id: mid("c1", "1.000001"),
                    text: "mine".into(),
                })
            });
            cx.run_until_parked();
            let c = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
            assert!(c.read_with(cx, |c, _| c.editing().is_some()));
            t.downgrade()
        };
        let session = shell.read_with(cx, |s, _| s.session().clone());
        session.update(cx, |s, cx| s.open(cid("c2"), cx));
        cx.run_until_parked();
        assert!(old.upgrade().is_none(), "the old timeline leaked");
        assert!(edits(&f).is_empty());
    }
}
