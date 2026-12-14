//! Reminders through `WorkspaceSession`: Parla keeps them when the provider has
//! none, and asks the provider when it has.

use std::sync::Arc;

use components::{ComposerSource, RemindersSource, SidebarSource};
use domain::test_support::{Call, FakeProvider, cid, conv, member, uid};
use domain::{Capabilities, ChatProvider, FixedNow, RemindTarget, ReminderId, SlashCommand};
use gpui::{AppContext as _, Entity, TestAppContext};
use jiff::Timestamp;
use parla::session::WorkspaceSession;
use store::{MemoryStore, Store};

/// 2026-11-15 10:00:00 UTC.
const NOW: i64 = 1_794_736_800;

fn setup(
    cx: &mut TestAppContext,
    server: bool,
    store: Arc<dyn Store>,
) -> (Arc<FakeProvider>, Entity<WorkspaceSession>) {
    setup_caps(
        cx,
        Capabilities {
            reminders: server,
            ..Capabilities::default()
        },
        store,
    )
}

fn setup_caps(
    cx: &mut TestAppContext,
    caps: Capabilities,
    store: Arc<dyn Store>,
) -> (Arc<FakeProvider>, Entity<WorkspaceSession>) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(cx, Arc::new(FixedNow(Timestamp::from_second(NOW).unwrap())));
    });
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Other"));
    let p: Arc<dyn ChatProvider> = provider.clone();
    let session = cx.new(|cx| WorkspaceSession::new(p, store, cx));
    cx.run_until_parked();
    (provider, session)
}

fn texts(s: &WorkspaceSession) -> Vec<String> {
    s.reminders()
        .map(|all| all.iter().map(|r| r.text.to_string()).collect())
        .unwrap_or_default()
}

#[gpui::test]
async fn local_reminders_are_kept_and_survive_a_restart(cx: &mut TestAppContext) {
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (provider, s) = setup(cx, false, store.clone());
    // The list is loaded (empty) at startup, so the view is not stuck loading.
    s.read_with(cx, |s, _| assert_eq!(s.reminders(), Some(&[][..])));
    s.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "in 20 minutes".into(), cx)
    });
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert_eq!(texts(s), ["stretch"]);
        let r = &s.reminders().unwrap()[0];
        assert_eq!(r.due, Some(NOW + 20 * 60));
        assert_eq!(s.reminders_entry(), Some(1));
    });
    assert!(
        provider
            .calls()
            .iter()
            .all(|c| !matches!(c, Call::AddReminder { .. }))
    );
    // A second session over the same store sees it, and complete and delete stick.
    let (_p2, s2) = setup(cx, false, store.clone());
    s2.read_with(cx, |s, _| assert_eq!(texts(s), ["stretch"]));
    let id = s2.read_with(cx, |s, _| s.reminders().unwrap()[0].id.clone());
    s2.update(cx, |s, cx| RemindersSource::complete(s, id.clone(), cx));
    cx.run_until_parked();
    s2.read_with(cx, |s, _| {
        assert!(s.reminders().unwrap()[0].completed);
        assert_eq!(s.reminders_entry(), Some(0));
    });
    let (_p3, s3) = setup(cx, false, store.clone());
    s3.read_with(cx, |s, _| assert!(s.reminders().unwrap()[0].completed));
    s3.update(cx, |s, cx| RemindersSource::delete(s, id, cx));
    cx.run_until_parked();
    let (_p4, s4) = setup(cx, false, store);
    s4.read_with(cx, |s, _| assert!(texts(s).is_empty()));
}

#[gpui::test]
async fn local_mode_only_accepts_times_it_can_place(cx: &mut TestAppContext) {
    let (_p, s) = setup(cx, false, Arc::new(MemoryStore::default()));
    s.read_with(cx, |s, cx| {
        assert!(s.local());
        assert!(s.when_ok("tomorrow at 09:00", cx));
        assert!(!s.when_ok("every other tuesday", cx));
        assert!(!s.when_ok("today at 09:00", cx), "already past");
    });
}

#[gpui::test]
async fn slash_remind_me_is_kept_locally(cx: &mut TestAppContext) {
    let (_p, s) = setup(cx, false, Arc::new(MemoryStore::default()));
    let remind = |target: RemindTarget, when: &str| SlashCommand::Remind {
        target,
        what: "call back".into(),
        when: when.into(),
    };
    let r = s.update(cx, |s, cx| {
        ComposerSource::run_slash(
            s,
            remind(RemindTarget::Me, "in 2 hours"),
            &cid("C1"),
            None,
            cx,
        )
    });
    assert_eq!(r, Ok(()));
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert_eq!(texts(s), ["call back"]);
        assert_eq!(s.reminders().unwrap()[0].due, Some(NOW + 2 * 3600));
    });
    // For someone else, or at a time Parla cannot place: refused, nothing kept.
    for (t, w) in [
        (RemindTarget::Person("u2".into()), "in 2 hours"),
        (RemindTarget::Me, "every other tuesday"),
    ] {
        let r = s.update(cx, |s, cx| {
            ComposerSource::run_slash(s, remind(t, w), &cid("C1"), None, cx)
        });
        assert!(r.is_err());
    }
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert_eq!(texts(s).len(), 1));
}

#[gpui::test]
async fn provider_reminders_still_go_to_the_provider(cx: &mut TestAppContext) {
    let caps = Capabilities {
        reminders: true,
        reminder_repeat: true,
        ..Capabilities::default()
    };
    let (provider, s) = setup_caps(cx, caps, Arc::new(MemoryStore::default()));
    assert!(s.read_with(cx, |s, _| !s.local()));
    s.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "every monday".into(), cx)
    });
    s.update(cx, |s, cx| {
        RemindersSource::complete(s, ReminderId(Arc::from("r1")), cx)
    });
    cx.run_until_parked();
    let calls = provider.calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        Call::AddReminder { text, when, .. } if text == "stretch" && when == "every monday"
    )));
    // The grammar is the provider's; Parla only checks its shape.
    s.read_with(cx, |s, cx| assert!(s.when_ok("every other tuesday", cx)));
}

/// A load that answers after the user added a reminder keeps that reminder
/// (a store that failed to open and was opened again meanwhile).
#[test]
fn a_load_keeps_reminders_added_before_it_arrived() {
    use domain::{Bootstrap, Input, Reminder, WorkspaceState, reduce};
    let mut s = WorkspaceState::new(settings::WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![],
            members: vec![],
        }),
    );
    reduce(
        &mut s,
        Input::AddLocalReminder {
            id: ReminderId(Arc::from("mine")),
            text: Arc::from("mine"),
            due: 100,
            recurring: false,
            interval_secs: 0,
            user: uid("me"),
            link: None,
        },
    );
    let stored = Reminder {
        id: ReminderId(Arc::from("stored")),
        text: Arc::from("stored"),
        due: Some(50),
        ..s.reminders.as_ref().unwrap()[0].clone()
    };
    reduce(&mut s, Input::LocalRemindersLoaded(vec![stored]));
    let mut ids: Vec<_> = s
        .reminders
        .iter()
        .flatten()
        .map(|r| r.id.0.to_string())
        .collect();
    ids.sort();
    assert_eq!(ids, ["mine", "stored"]);
}

#[gpui::test]
async fn a_provider_reminder_gets_the_time_parla_read(cx: &mut TestAppContext) {
    let (provider, s) = setup(cx, true, Arc::new(MemoryStore::default()));
    s.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "in 20 minutes".into(), cx)
    });
    cx.run_until_parked();
    assert!(provider.calls().iter().any(|c| matches!(
        c,
        Call::AddReminder { due: Some(d), .. } if d.at == NOW + 20 * 60
    )));
}

#[gpui::test]
async fn a_provider_that_snoozes_reports_it_and_is_asked(cx: &mut TestAppContext) {
    let caps = Capabilities {
        reminders: true,
        reminder_snooze: true,
        ..Capabilities::default()
    };
    let (provider, s) = setup_caps(cx, caps, Arc::new(MemoryStore::default()));
    assert!(s.read_with(cx, |s, _| s.can_snooze() && !s.local()));
    s.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "in 20 minutes".into(), cx)
    });
    cx.run_until_parked();
    let id = s.read_with(cx, |s, _| s.reminders().unwrap()[0].id.clone());
    s.update(cx, |s, cx| {
        RemindersSource::snooze(s, id.clone(), NOW + 3600, cx)
    });
    cx.run_until_parked();
    assert!(provider.calls().iter().any(|c| matches!(
        c,
        Call::SnoozeReminder { id: i, until } if *i == id && *until == NOW + 3600
    )));
    s.read_with(cx, |s, _| {
        assert_eq!(s.reminders().unwrap()[0].due, Some(NOW + 3600));
    });
}

#[gpui::test]
async fn a_provider_without_snooze_does_not_offer_it(cx: &mut TestAppContext) {
    let (_p, s) = setup(cx, true, Arc::new(MemoryStore::default()));
    assert!(s.read_with(cx, |s, _| !s.can_snooze()));
}

fn local_row(id: &str, text: &str, due: i64, completed: bool) -> domain::Reminder {
    domain::Reminder {
        id: ReminderId(Arc::from(id)),
        text: Arc::from(text),
        due: Some(due),
        recurring: false,
        interval_secs: 0,
        completed,
        fired: false,
        for_user: uid("u1"),
        link: None,
        snoozed_until: None,
    }
}

fn ws() -> settings::WorkspaceKey {
    settings::WorkspaceKey::new("fake", "w1")
}

#[gpui::test]
async fn local_reminders_move_to_a_provider_that_keeps_them_now(cx: &mut TestAppContext) {
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let mut about = local_row("about", "", NOW - 500, false);
    about.link = Some(domain::ReminderLink::new(
        domain::test_support::mid("C1", "1.0"),
        None,
        "hello",
    ));
    for r in [
        local_row("done", "old", NOW + 10, true),
        local_row("text", "stretch", NOW + 600, false),
        about,
    ] {
        store
            .apply(&ws(), domain::PersistOp::LocalReminderPut(r))
            .await
            .unwrap();
    }
    let caps = Capabilities {
        reminders: true,
        message_reminders: true,
        ..Capabilities::default()
    };
    let (provider, _s) = setup_caps(cx, caps, store.clone());
    let calls = provider.calls();
    assert!(calls.iter().any(|c| matches!(
        c,
        Call::AddReminder { text, due: Some(d), .. }
            if text == "stretch" && d.at == NOW + 600 && !d.recurring
    )));
    // A time already past goes as now.
    assert!(calls.iter().any(|c| matches!(
        c,
        Call::RemindMessage { id, due } if id.ts.0.as_ref() == "1.0" && *due == NOW
    )));
    assert!(store.local_reminders(&ws()).await.unwrap().is_empty());
}

#[gpui::test]
async fn a_refused_migration_keeps_the_local_row_for_the_next_start(cx: &mut TestAppContext) {
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    store
        .apply(
            &ws(),
            domain::PersistOp::LocalReminderPut(local_row("text", "stretch", NOW + 600, false)),
        )
        .await
        .unwrap();
    // Reminders are on but adding fails: the fake refuses without the capability.
    let caps = Capabilities {
        reminders: true,
        message_reminders: true,
        ..Capabilities::default()
    };
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.fail_next(
        domain::test_support::Op::AddReminder,
        domain::ProviderError::Network("down".into()),
    );
    let p: Arc<dyn ChatProvider> = provider.clone();
    let _s = cx.new(|cx| WorkspaceSession::new(p, store.clone(), cx));
    cx.run_until_parked();
    assert_eq!(store.local_reminders(&ws()).await.unwrap().len(), 1);
}

#[gpui::test]
async fn a_provider_without_repeat_refuses_repeating_times(cx: &mut TestAppContext) {
    let caps = Capabilities {
        reminders: true,
        ..Capabilities::default()
    };
    let (provider, s) = setup_caps(cx, caps, Arc::new(MemoryStore::default()));
    s.read_with(cx, |s, cx| {
        assert!(!s.when_ok("every monday", cx));
        assert!(s.when_ok("in 2 hours", cx));
        assert!(s.when_ok("tomorrow at 09:00", cx));
    });
    s.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "every monday".into(), cx)
    });
    cx.run_until_parked();
    assert!(
        provider
            .calls()
            .iter()
            .all(|c| !matches!(c, Call::AddReminder { .. }))
    );
}

#[gpui::test]
async fn remind_someone_else_is_refused_without_a_call(cx: &mut TestAppContext) {
    let caps = Capabilities {
        reminders: true,
        ..Capabilities::default()
    };
    let (provider, s) = setup_caps(cx, caps, Arc::new(MemoryStore::default()));
    let cmd = match domain::parse_slash("/remind @ana x in 2 hours") {
        Some(Ok(c)) => c,
        other => panic!("{other:?}"),
    };
    let res = s.update(cx, |s, cx| {
        ComposerSource::run_slash(s, cmd, &cid("C1"), None, cx)
    });
    assert_eq!(res, Err(domain::SlashError::RemindOthersUnsupported));
    cx.run_until_parked();
    assert!(
        provider
            .calls()
            .iter()
            .all(|c| !matches!(c, Call::AddReminder { .. }))
    );
}
