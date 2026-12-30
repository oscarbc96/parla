//! A refused save or reminder write says why once and leaves the real state
//! on screen (FakeProvider, the real window).

use std::sync::Arc;

use components::{CollectionsSource, MessageAction, RemindersSource, Toasts, copy_feedback};
use domain::test_support::{FakeFactory, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider as _, Input, MessageId, ProviderError, RemindPreset, Reminder,
    SavedChange, SavedItem,
};
use gpui::{TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::session::WorkspaceSession;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

const DUE: i64 = 4_000_000_000;

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

type View<'a> = (
    tempfile::TempDir,
    gpui::Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut VisualTestContext,
);

async fn window(cx: &mut TestAppContext, caps: Capabilities, seeded: bool) -> View<'_> {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        components::set_motion(cx, components::Motion::Frozen);
    });
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Bob"));
    let mut m = msg("C1", "1700000100.000000", "save me");
    m.author = Some(uid("u2"));
    provider.add_message(m);
    if seeded {
        provider.remind_message(&mid(), DUE).await.unwrap();
    }
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = session(&view, vcx);
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    (dir, view, provider, vcx)
}

fn session(
    view: &gpui::Entity<RootView>,
    cx: &mut VisualTestContext,
) -> gpui::Entity<WorkspaceSession> {
    view.read_with(cx, |v, _| v.session().unwrap().clone())
}

fn toast_titles(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        Toasts::target(cx)
            .map(|s| {
                s.read(cx)
                    .visible()
                    .iter()
                    .map(|t| t.title.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn marked(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| copy_feedback::pending(cx))
}

fn open_reminders(
    session: &gpui::Entity<WorkspaceSession>,
    cx: &mut VisualTestContext,
) -> Reminder {
    session.update(cx, |s, cx| components::SidebarSource::open_reminders(s, cx));
    cx.run_until_parked();
    session.read_with(cx, |s, _| {
        let all = s.state().reminders.as_ref().expect("reminders loaded");
        assert_eq!(all.len(), 1);
        all[0].clone()
    })
}

fn only_reminder(session: &gpui::Entity<WorkspaceSession>, cx: &mut VisualTestContext) -> Reminder {
    session.read_with(cx, |s, _| {
        let all = s.state().reminders.as_ref().expect("reminders loaded");
        assert_eq!(all.len(), 1);
        all[0].clone()
    })
}

fn reminder_caps() -> Capabilities {
    Capabilities {
        reminders: true,
        message_reminders: true,
        reminder_snooze: true,
        ..Default::default()
    }
}

#[gpui::test]
async fn a_refused_save_says_why_and_restores_the_message(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(
        cx,
        Capabilities {
            saved: true,
            ..Default::default()
        },
        false,
    )
    .await;
    p.fail_next(Op::SetSaved, ProviderError::Network("down".into()));
    let tl = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    cx.update(|w, cx| tl.update(cx, |t, cx| t.run_action(MessageAction::Save, mid(), w, cx)));
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not save the message: network error: down"]
    );
    assert!(!marked(cx));
    session(&view, cx).read_with(cx, |s, _| {
        assert!(
            !s.state().windows[&cid("C1")]
                .messages()
                .iter()
                .find(|m| m.id == mid())
                .expect("message on screen")
                .saved
        );
    });
}

#[gpui::test]
async fn a_refused_unsave_says_why_and_keeps_the_message_saved(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(
        cx,
        Capabilities {
            saved: true,
            ..Default::default()
        },
        false,
    )
    .await;
    let tl = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    cx.update(|w, cx| tl.update(cx, |t, cx| t.run_action(MessageAction::Save, mid(), w, cx)));
    cx.run_until_parked();
    p.fail_next(Op::SetSaved, ProviderError::Network("down".into()));
    cx.update(|w, cx| {
        tl.update(cx, |t, cx| {
            t.run_action(MessageAction::RemoveSaved, mid(), w, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not remove the saved message: network error: down"]
    );
    session(&view, cx).read_with(cx, |s, _| {
        assert!(
            s.state().windows[&cid("C1")]
                .messages()
                .iter()
                .find(|m| m.id == mid())
                .expect("message on screen")
                .saved
        );
    });
}

#[gpui::test]
async fn a_refused_reminder_add_says_why_and_adds_no_row(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(cx, reminder_caps(), false).await;
    let session = session(&view, cx);
    p.fail_next(Op::AddReminder, ProviderError::Network("down".into()));
    session.update(cx, |s, cx| {
        RemindersSource::add(s, "stretch".into(), "in 20 minutes".into(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not add the reminder: network error: down"]
    );
    session.read_with(cx, |s, _| {
        assert!(
            s.state()
                .reminders
                .as_ref()
                .is_some_and(|all| all.is_empty())
        );
    });
}

#[gpui::test]
async fn a_refused_message_reminder_says_why_and_adds_no_row(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(cx, reminder_caps(), false).await;
    p.fail_next(Op::RemindMessage, ProviderError::Network("down".into()));
    let tl = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    tl.update(cx, |t, cx| t.remind(mid(), RemindPreset::In1Hour, cx));
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not remind you about the message: network error: down"]
    );
    assert!(!marked(cx));
    session(&view, cx).read_with(cx, |s, _| {
        assert!(
            s.state()
                .reminders
                .as_ref()
                .is_some_and(|all| all.is_empty())
        );
    });
}

#[gpui::test]
async fn a_refused_reminder_completion_says_why_and_restores_the_row(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(cx, reminder_caps(), true).await;
    let session = session(&view, cx);
    let before = open_reminders(&session, cx);
    p.fail_next(Op::CompleteReminder, ProviderError::Network("down".into()));
    session.update(cx, |s, cx| {
        RemindersSource::complete(s, before.id.clone(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not complete the reminder: network error: down"]
    );
    let after = only_reminder(&session, cx);
    assert_eq!(after.id, before.id);
    assert!(!after.completed);
}

#[gpui::test]
async fn a_refused_reminder_delete_says_why_and_restores_the_row(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(cx, reminder_caps(), true).await;
    let session = session(&view, cx);
    let before = open_reminders(&session, cx);
    p.fail_next(Op::DeleteReminder, ProviderError::Network("down".into()));
    session.update(cx, |s, cx| {
        RemindersSource::delete(s, before.id.clone(), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not delete the reminder: network error: down"]
    );
    let after = only_reminder(&session, cx);
    assert_eq!(after.id, before.id);
    assert!(!after.completed);
}

#[gpui::test]
async fn a_refused_reminder_snooze_says_why_and_restores_the_row(cx: &mut TestAppContext) {
    let (_dir, view, p, cx) = window(cx, reminder_caps(), true).await;
    let session = session(&view, cx);
    let before = open_reminders(&session, cx);
    p.fail_next(Op::SnoozeReminder, ProviderError::Network("down".into()));
    session.update(cx, |s, cx| {
        RemindersSource::snooze(s, before.id.clone(), DUE + 3600, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        toast_titles(cx),
        ["Could not snooze the reminder: network error: down"]
    );
    let after = only_reminder(&session, cx);
    assert_eq!(after.id, before.id);
    assert_eq!(after.due, Some(DUE));
}

#[gpui::test]
async fn a_refused_saved_item_change_says_what_failed_once_and_restores_it(
    cx: &mut TestAppContext,
) {
    let caps = Capabilities {
        saved: true,
        saved_manage: true,
        saved_archive: true,
        ..Default::default()
    };
    let (_dir, view, p, cx) = window(cx, caps, false).await;
    let item = SavedItem {
        message: mid(),
        saved_at: 5,
        due: Some(DUE),
        done: false,
        archived: false,
    };
    p.set_saved_items(vec![item.clone()]);
    let session = session(&view, cx);
    session.update(cx, |s, cx| {
        CollectionsSource::dispatch(s, Input::OpenSaved, cx)
    });
    cx.run_until_parked();
    let none = SavedChange::default();
    let cases = [
        (
            SavedChange {
                done: Some(true),
                ..none.clone()
            },
            "Could not mark the saved item as done: network error: down",
        ),
        (
            SavedChange {
                done: Some(false),
                ..none.clone()
            },
            "Could not mark the saved item as not done: network error: down",
        ),
        (
            SavedChange {
                archived: Some(true),
                ..none.clone()
            },
            "Could not archive the saved item: network error: down",
        ),
        (
            SavedChange {
                archived: Some(false),
                ..none.clone()
            },
            "Could not unarchive the saved item: network error: down",
        ),
        (
            SavedChange {
                due: Some(Some(DUE + 60)),
                ..none.clone()
            },
            "Could not set the due date: network error: down",
        ),
        (
            SavedChange {
                due: Some(None),
                ..none.clone()
            },
            "Could not clear the due date: network error: down",
        ),
    ];
    for (change, said) in cases {
        cx.update(|_, cx| {
            if let Some(toasts) = Toasts::target(cx) {
                toasts.update(cx, |t, cx| {
                    let ids: Vec<_> = t.visible().iter().map(|t| t.id).collect();
                    ids.into_iter().for_each(|id| t.dismiss(id, cx));
                });
            }
        });
        // Offline: the write and the read after it both fail.
        p.fail_next(Op::UpdateSaved, ProviderError::Network("down".into()));
        p.fail_next(Op::Saved, ProviderError::Network("down".into()));
        session.update(cx, |s, cx| {
            CollectionsSource::dispatch(s, Input::UpdateSaved { id: mid(), change }, cx)
        });
        cx.run_until_parked();
        assert_eq!(toast_titles(cx), [said]);
        session.read_with(cx, |s, _| {
            assert_eq!(
                s.state().saved.as_ref().unwrap().items,
                std::slice::from_ref(&item)
            );
        });
    }
}
