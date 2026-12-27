//! A success mark belongs to what it confirms: undoing the action, a failed
//! action or another subject takes it away (FakeProvider, the real window).
use std::sync::Arc;
use std::time::Duration;

use components::{MessageAction, SavedView, copy_feedback};
use domain::test_support::{FakeFactory, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId, ProviderError, RemindPreset};
use gpui::{AppContext as _, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

type View<'a> = (
    gpui::Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut VisualTestContext,
);

fn window(cx: &mut TestAppContext) -> View<'_> {
    let caps = Capabilities {
        saved: true,
        reminders: true,
        message_reminders: true,
        scheduled_send: true,
        ..Default::default()
    };
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Bob"));
    let mut m = msg("C1", "1700000100.000000", "save me");
    m.author = Some(uid("u2"));
    provider.add_message(m);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    (view, provider, vcx)
}

fn run(view: &gpui::Entity<RootView>, action: MessageAction, cx: &mut VisualTestContext) {
    let tl = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    cx.update(|w, cx| tl.update(cx, |t, cx| t.run_action(action, mid(), w, cx)));
    cx.run_until_parked();
}

/// Whether some success mark shows (and holds its timer).
fn marked(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| copy_feedback::pending(cx))
}

fn advance(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

#[gpui::test]
async fn save_unsave_save_again_keeps_only_the_new_mark(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    run(&view, MessageAction::Save, cx);
    assert!(marked(cx));
    advance(cx, 1000);
    run(&view, MessageAction::RemoveSaved, cx);
    assert!(!marked(cx), "nothing is saved, nothing says so");
    run(&view, MessageAction::Save, cx);
    advance(cx, 1000);
    assert!(marked(cx), "the first timer is gone");
    advance(cx, 600);
    assert!(!marked(cx));
}

#[gpui::test]
async fn a_failed_save_takes_its_mark_away(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, p, cx) = window(cx);
    p.fail_next(Op::SetSaved, ProviderError::Network("down".into()));
    run(&view, MessageAction::Save, cx);
    assert!(!marked(cx));
}

#[gpui::test]
async fn a_failed_reminder_takes_its_mark_away(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, p, cx) = window(cx);
    let tl = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    tl.update(cx, |t, cx| t.remind(mid(), RemindPreset::In1Hour, cx));
    cx.run_until_parked();
    assert!(marked(cx), "a reminder that works is marked");
    advance(cx, 2000);
    p.fail_next(Op::RemindMessage, ProviderError::Network("down".into()));
    tl.update(cx, |t, cx| t.remind(mid(), RemindPreset::In1Hour, cx));
    cx.run_until_parked();
    assert!(!marked(cx));
}

fn schedule(view: &gpui::Entity<RootView>, cx: &mut VisualTestContext) {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    cx.update(|w, cx| {
        composer.update(cx, |c, cx| {
            let h = gpui::Focusable::focus_handle(c, cx);
            w.focus(&h, cx);
        })
    });
    cx.simulate_input("later");
    composer.update(cx, |c, cx| c.open_send_later(cx));
    composer.update_in(cx, |c, w, cx| c.choose_send_later(0, w, cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn a_failed_schedule_takes_its_mark_away(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, p, cx) = window(cx);
    schedule(&view, cx);
    assert!(marked(cx), "a schedule that works is marked");
    advance(cx, 2000);
    p.fail_next(Op::Schedule, ProviderError::Network("down".into()));
    schedule(&view, cx);
    assert!(!marked(cx));
}

#[gpui::test]
async fn removing_a_save_from_later_takes_its_mark_away(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    run(&view, MessageAction::Save, cx);
    assert!(marked(cx));
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    let later = cx.new(|cx| SavedView::new(session, cx));
    later.update(cx, |v, cx| v.remove(mid(), cx));
    cx.run_until_parked();
    assert!(!marked(cx), "nothing is saved, nothing says so");
}
