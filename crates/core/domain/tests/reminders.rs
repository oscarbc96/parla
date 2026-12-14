use std::sync::Arc;

use domain::test_support::uid;
use domain::{
    Bootstrap, CallOutput, Changed, Effect, Input, Load, Loaded, ProviderCall, ProviderError,
    ProviderEvent, Reminder, ReminderId, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![],
            members: vec![],
        }),
    );
    // These tests cover the provider path; without the capability Parla keeps
    // reminders itself (`reminders_local.rs`).
    s.caps.reminders = true;
    s
}

fn reminder(id: &str, completed: bool) -> Reminder {
    Reminder {
        id: ReminderId(Arc::from(id)),
        text: Arc::from(id),
        due: None,
        recurring: false,
        completed,
        fired: false,
        interval_secs: 0,
        for_user: uid("me"),
        link: None,
        snoozed_until: None,
    }
}

fn call(fx: &[Effect]) -> Option<ProviderCall> {
    fx.iter().find_map(|e| match e {
        Effect::Call(c) => Some(c.clone()),
        _ => None,
    })
}

fn changed(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Changed(Changed::Reminders)))
}

#[test]
fn add_emits_call() {
    let mut s = state();
    let text: Arc<str> = Arc::from("stretch");
    let when: Arc<str> = Arc::from("in 20 minutes");
    let fx = reduce(
        &mut s,
        Input::AddReminder {
            text: text.clone(),
            when: when.clone(),
            due: None,
            user: Some(uid("U1")),
        },
    );
    match call(&fx).expect("call") {
        ProviderCall::AddReminder {
            text: t,
            when: w,
            user,
            ..
        } => {
            assert_eq!(t, text);
            assert_eq!(w, when);
            assert_eq!(user, Some(uid("U1")));
        }
        other => panic!("{other:?}"),
    }
    assert!(s.reminders.is_none());

    // The provider answers with the reminder it stored, which is now listed.
    let r = reminder("rem-1", false);
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::AddReminder {
                text,
                when,
                due: None,
                user: Some(uid("U1")),
            },
            result: Ok(CallOutput::Reminder(r.clone())),
        },
    );
    assert_eq!(s.reminders.as_deref(), Some(std::slice::from_ref(&r)));
    assert!(changed(&fx));
}

#[test]
fn complete_optimistic_and_rollback() {
    let mut s = state();
    let r = reminder("rem-1", false);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );

    let fx = reduce(&mut s, Input::CompleteReminder(r.id.clone()));
    assert!(s.reminders.as_ref().unwrap()[0].completed);
    assert!(changed(&fx));
    assert!(matches!(
        call(&fx),
        Some(ProviderCall::CompleteReminder(id)) if id == r.id
    ));

    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::CompleteReminder(r.id),
            result: Err(ProviderError::Network("down".into())),
        },
    );
    assert!(!s.reminders.as_ref().unwrap()[0].completed);
    assert!(changed(&fx));
}

#[test]
fn delete_optimistic_and_rollback() {
    let mut s = state();
    let one = reminder("rem-1", false);
    let two = reminder("rem-2", false);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![one.clone(), two.clone()]))),
    );

    let fx = reduce(&mut s, Input::DeleteReminder(two.id.clone()));
    assert_eq!(
        s.reminders
            .as_ref()
            .unwrap()
            .iter()
            .map(|r| &r.id)
            .collect::<Vec<_>>(),
        vec![&one.id]
    );
    assert!(changed(&fx));
    assert!(matches!(
        call(&fx),
        Some(ProviderCall::DeleteReminder(id)) if id == two.id
    ));

    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::DeleteReminder(two.id.clone()),
            result: Err(ProviderError::Network("down".into())),
        },
    );
    assert_eq!(
        s.reminders.as_ref().unwrap(),
        &vec![one.clone(), two.clone()]
    );
    assert!(changed(&fx));

    // An accepted delete keeps nothing for undo: a later refusal of the same
    // id (a stale answer) must not resurrect it.
    reduce(&mut s, Input::DeleteReminder(two.id.clone()));
    reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::DeleteReminder(two.id.clone()),
            result: Ok(CallOutput::None),
        },
    );
    reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::DeleteReminder(two.id),
            result: Err(ProviderError::Network("late".into())),
        },
    );
    assert_eq!(s.reminders.as_ref().unwrap(), &vec![one]);
}

#[test]
fn changed_event_refetches() {
    let mut s = state();
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
    assert!(matches!(fx.as_slice(), [Effect::Load(Load::Reminders)]));

    // Opening the list loads it once; later opens use what is held.
    let mut s = state();
    let fx = reduce(&mut s, Input::OpenReminders);
    assert!(matches!(fx.as_slice(), [Effect::Load(Load::Reminders)]));

    let r = reminder("rem-1", false);
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Reminders(vec![r]))));
    assert!(changed(&fx));
    assert!(s.reminders.is_some());
    assert!(reduce(&mut s, Input::OpenReminders).is_empty());
}

fn reloads(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Load(Load::Reminders)))
}

#[test]
fn delete_of_a_gone_reminder_stays_deleted_and_reloads() {
    let mut s = state();
    let one = reminder("rem-1", false);
    let two = reminder("rem-2", false);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![one.clone(), two.clone()]))),
    );
    reduce(&mut s, Input::DeleteReminder(two.id.clone()));
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::DeleteReminder(two.id.clone()),
            result: Err(ProviderError::NotAllowed("not_found".into())),
        },
    );
    // Not resurrected, and the server's list is fetched to settle.
    assert_eq!(s.reminders.as_ref().unwrap(), &vec![one]);
    assert!(reloads(&fx));
    // The undo entry is gone: a stale refusal cannot bring it back either.
    reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::DeleteReminder(two.id),
            result: Err(ProviderError::Network("late".into())),
        },
    );
    assert_eq!(s.reminders.as_ref().unwrap().len(), 1);
}

#[test]
fn complete_of_a_gone_reminder_reloads() {
    let mut s = state();
    let r = reminder("rem-1", false);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );
    reduce(&mut s, Input::CompleteReminder(r.id.clone()));
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::CompleteReminder(r.id),
            result: Err(ProviderError::NotAllowed("not_found".into())),
        },
    );
    assert!(reloads(&fx));
}

#[test]
fn failed_add_reloads_once_so_a_stored_reminder_shows() {
    let mut s = state();
    let add = ProviderCall::AddReminder {
        text: Arc::from("x"),
        when: Arc::from("in 1 minute"),
        due: None,
        user: None,
    };
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: add,
            result: Err(ProviderError::Other(
                "reminders.add failed: no_reminder_in_response".into(),
            )),
        },
    );
    assert_eq!(
        fx.iter()
            .filter(|e| matches!(e, Effect::Load(Load::Reminders)))
            .count(),
        1
    );
}

fn linked(id: &str, message: &str, excerpt: &str) -> Reminder {
    Reminder {
        link: Some(domain::ReminderLink {
            message: domain::MessageId {
                conversation: domain::ConversationId(Arc::from("C1")),
                ts: domain::MessageTs(Arc::from(message)),
            },
            author: None,
            excerpt: Arc::from(excerpt),
        }),
        ..reminder(id, false)
    }
}

#[test]
fn add_carries_the_resolved_due() {
    let mut s = state();
    let due = domain::Due {
        at: 1_000,
        recurring: false,
        interval_secs: 0,
    };
    let fx = reduce(
        &mut s,
        Input::AddReminder {
            text: Arc::from("x"),
            when: Arc::from("in 1 minute"),
            user: None,
            due: Some(due),
        },
    );
    assert!(matches!(
        call(&fx),
        Some(ProviderCall::AddReminder { due: Some(d), .. }) if d == due
    ));
}

#[test]
fn snooze_on_a_provider_with_the_capability_moves_due_and_calls() {
    let mut s = state();
    s.caps.reminder_snooze = true;
    let mut r = reminder("rem-1", true);
    r.due = Some(10);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );

    let fx = reduce(
        &mut s,
        Input::SnoozeReminder {
            id: r.id.clone(),
            until: 500,
        },
    );
    let got = &s.reminders.as_ref().unwrap()[0];
    assert_eq!(got.due, Some(500));
    assert!(!got.completed);
    assert!(changed(&fx));
    assert!(matches!(
        call(&fx),
        Some(ProviderCall::SnoozeReminder { id, until: 500 }) if id == r.id
    ));

    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::SnoozeReminder {
                id: r.id,
                until: 500,
            },
            result: Err(ProviderError::Network("down".into())),
        },
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::Reminders)))
    );
}

#[test]
fn snooze_without_the_capability_does_nothing() {
    let mut s = state();
    let mut r = reminder("rem-1", false);
    r.due = Some(10);
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );
    let fx = reduce(
        &mut s,
        Input::SnoozeReminder {
            id: r.id,
            until: 500,
        },
    );
    assert!(fx.is_empty());
    assert_eq!(s.reminders.as_ref().unwrap()[0].due, Some(10));
}

fn message_link(excerpt: &str) -> domain::ReminderLink {
    linked("x", "1.0", excerpt).link.unwrap()
}

#[test]
fn remind_about_a_message_emits_the_call_and_keeps_the_sent_link() {
    let mut s = state();
    s.caps.message_reminders = true;
    let link = message_link("hello there");
    let fx = reduce(
        &mut s,
        Input::RemindAboutMessage {
            message: link.message.clone(),
            due: 700,
            link: link.clone(),
        },
    );
    let call_sent = call(&fx).expect("call");
    assert!(matches!(
        &call_sent,
        ProviderCall::RemindMessage { due: 700, .. }
    ));

    // The provider knew no text: the link Parla sent fills it in.
    let mut stored = linked("rem-9", "1.0", "");
    stored.due = Some(700);
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: call_sent.clone(),
            result: Ok(CallOutput::Reminder(stored)),
        },
    );
    let got = &s.reminders.as_ref().unwrap()[0];
    assert_eq!(got.link.as_ref().unwrap().excerpt.as_ref(), "hello there");
    assert!(changed(&fx));

    // A failure reloads.
    let fx = reduce(
        &mut s,
        Input::CallFinished {
            call: call_sent,
            result: Err(ProviderError::Network("down".into())),
        },
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::Reminders)))
    );
}

#[test]
fn remind_about_a_message_needs_the_capability() {
    let mut s = state();
    let link = message_link("hi");
    let fx = reduce(
        &mut s,
        Input::RemindAboutMessage {
            message: link.message.clone(),
            due: 700,
            link,
        },
    );
    assert!(call(&fx).is_none());
}

fn count_loads(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Load(Load::Reminders)))
        .count()
}

#[test]
fn changes_during_a_load_give_one_follow_up_load() {
    let mut s = state();
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
    assert_eq!(count_loads(&fx), 1);
    // Two more changes while that load is out: none asks now.
    for _ in 0..2 {
        let fx = reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
        assert_eq!(count_loads(&fx), 0);
    }
    // The answer lands: exactly one more read.
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Reminders(vec![]))));
    assert_eq!(count_loads(&fx), 1);
    // That one lands with nothing more pending.
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Reminders(vec![]))));
    assert_eq!(count_loads(&fx), 0);
    // A later change loads again.
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
    assert_eq!(count_loads(&fx), 1);
}

#[test]
fn a_failed_load_frees_the_loader() {
    let mut s = state();
    reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
    let fx = reduce(
        &mut s,
        Input::Loaded(Err((Load::Reminders, ProviderError::Network("x".into())))),
    );
    assert_eq!(count_loads(&fx), 0);
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::RemindersChanged));
    assert_eq!(count_loads(&fx), 1);
}

fn message_loads(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Load(Load::Message(_))))
        .count()
}

#[test]
fn a_link_message_that_failed_to_load_is_not_asked_for_again() {
    let mut s = state();
    let r = linked("rem-1", "1.0", "");
    let id = r.link.as_ref().unwrap().message.clone();
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );
    assert_eq!(message_loads(&fx), 1);
    reduce(
        &mut s,
        Input::Loaded(Err((
            Load::Message(id),
            ProviderError::NotAllowed("x".into()),
        ))),
    );
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );
    assert_eq!(message_loads(&fx), 0);
    // A reconnect forgets the failure.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::Connected { reconnect: true }),
    );
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Reminders(vec![r]))));
    assert_eq!(message_loads(&fx), 1);
}

#[test]
fn a_link_message_that_failed_on_the_network_is_asked_again() {
    let mut s = state();
    let r = linked("rem-1", "1.0", "");
    let id = r.link.as_ref().unwrap().message.clone();
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![r.clone()]))),
    );
    reduce(
        &mut s,
        Input::Loaded(Err((Load::Message(id), ProviderError::Network("x".into())))),
    );
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Reminders(vec![r]))));
    assert_eq!(message_loads(&fx), 1);
}

fn fill(message: &str, author: Option<&str>, excerpt: &str) -> domain::LinkText {
    domain::LinkText {
        message: linked("x", message, "").link.unwrap().message,
        author: author.map(uid),
        excerpt: Arc::from(excerpt),
    }
}

fn changes(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Changed(Changed::Reminders)))
        .count()
}

#[test]
fn link_texts_fill_empty_excerpts_in_one_change() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![
            linked("a", "1.0", ""),
            linked("b", "2.0", "kept"),
            linked("c", "3.0", ""),
        ]))),
    );
    let fx = reduce(
        &mut s,
        Input::ReminderLinkText(vec![
            fill("1.0", Some("ana"), "first"),
            fill("2.0", None, "ignored"),
            fill("3.0", None, "third"),
        ]),
    );
    assert_eq!(changes(&fx), 1);
    let all = s.reminders.as_ref().unwrap();
    let link = |i: usize| all[i].link.as_ref().unwrap();
    assert_eq!(link(0).excerpt.as_ref(), "first");
    assert_eq!(link(0).author, Some(uid("ana")));
    assert_eq!(link(1).excerpt.as_ref(), "kept");
    assert_eq!(link(2).excerpt.as_ref(), "third");
}

#[test]
fn link_texts_that_change_nothing_emit_no_change() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![linked("b", "2.0", "kept")]))),
    );
    let fx = reduce(
        &mut s,
        Input::ReminderLinkText(vec![fill("2.0", None, "other"), fill("9.0", None, "x")]),
    );
    assert_eq!(changes(&fx), 0);
}

#[test]
fn loading_reminders_asks_for_the_messages_they_are_about() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Loaded(Ok(Loaded::Reminders(vec![
            linked("a", "1.0", ""),
            linked("b", "2.0", "has text"),
        ]))),
    );
    let asked: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Load(Load::Message(id)) => Some(id.ts.0.to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(asked, vec!["1.0".to_string()]);
}

fn migrating_state() -> WorkspaceState {
    let mut s = state();
    s.caps.message_reminders = true;
    s
}

fn removed(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(domain::PersistOp::LocalReminderRemove(id)) => Some(id.0.to_string()),
            _ => None,
        })
        .collect()
}

fn migrations(fx: &[Effect]) -> Vec<(String, ProviderCall)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Call(ProviderCall::MigrateReminder { from, call }) => {
                Some((from.0.to_string(), (**call).clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn local_reminders_move_to_the_provider_and_go_only_after_it_accepts() {
    let mut s = migrating_state();
    let mut done = reminder("done", true);
    done.due = Some(5_000);
    let mut text = reminder("text", false);
    text.due = Some(5_000);
    let mut about = linked("about", "1.0", "hello");
    about.due = Some(2_000);
    // A past one-off, and a repeating one whose snooze comes first.
    let mut weekly = reminder("weekly", false);
    weekly.recurring = true;
    weekly.interval_secs = 604_800;
    weekly.due = Some(9_000);
    weekly.snoozed_until = Some(4_000);
    let fx = reduce(
        &mut s,
        Input::MigrateLocalReminders {
            rows: vec![done, text, about, weekly],
            now: 3_000,
        },
    );
    // The completed row is only dropped.
    assert_eq!(removed(&fx), vec!["done".to_string()]);
    let calls = migrations(&fx);
    assert_eq!(calls.len(), 3);
    let due_of = |c: &ProviderCall| match c {
        ProviderCall::AddReminder { due, text, .. } => (due.unwrap().at, text.to_string()),
        ProviderCall::RemindMessage { due, .. } => (*due, String::new()),
        other => panic!("{other:?}"),
    };
    assert_eq!(due_of(&calls[0].1), (5_000, "text".to_string()));
    // The link goes as a message reminder, in the past: now.
    assert!(matches!(&calls[1].1, ProviderCall::RemindMessage { .. }));
    assert_eq!(due_of(&calls[1].1).0, 3_000);
    // A series goes as a one-off at its next occurrence.
    let (at, _) = due_of(&calls[2].1);
    assert_eq!(at, 4_000);
    assert!(matches!(
        &calls[2].1,
        ProviderCall::AddReminder { due: Some(d), .. } if !d.recurring && d.interval_secs == 0
    ));

    // Accepted: the local row goes. Refused: it stays for the next start.
    let (from, call) = calls[0].clone();
    let ok = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::MigrateReminder {
                from: ReminderId(Arc::from(from.as_str())),
                call: Box::new(call),
            },
            result: Ok(CallOutput::Reminder(reminder("p-1", false))),
        },
    );
    assert_eq!(removed(&ok), vec!["text".to_string()]);
    let (from, call) = calls[1].clone();
    let err = reduce(
        &mut s,
        Input::CallFinished {
            call: ProviderCall::MigrateReminder {
                from: ReminderId(Arc::from(from.as_str())),
                call: Box::new(call),
            },
            result: Err(ProviderError::Network("down".into())),
        },
    );
    assert!(removed(&err).is_empty());
}

#[test]
fn local_reminders_stay_when_the_provider_cannot_take_a_resolved_time() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::MigrateLocalReminders {
            rows: vec![reminder("a", false), reminder("b", true)],
            now: 1,
        },
    );
    assert!(fx.is_empty());
}
