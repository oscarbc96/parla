//! The toast stack in the main window (FakeProvider): `Toasts::push` shows a
//! toast at the bottom right above the composer, its action runs and dismisses, it goes by itself.

use crate::support;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use components::{Toast, ToastKind, Toasts};
use domain::ChatProvider as _;
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use gpui::{TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

/// These tests read where a toast rests, so nothing moves in them, whatever the
/// OS "reduce motion" switch says (motion is tested in `components`).
fn hold_still(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
}

fn window(cx: &mut TestAppContext) -> (tempfile::TempDir, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, vcx) = window_in(cx, dir.path());
    (dir, vcx)
}

fn window_in<'a>(
    cx: &'a mut TestAppContext,
    dir: &std::path::Path,
) -> (gpui::Entity<RootView>, &'a mut VisualTestContext) {
    let (view, vcx, _) = window_with(cx, dir);
    (view, vcx)
}

/// [`window_in`] with the provider, to see what it was asked.
fn window_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &std::path::Path,
) -> (
    gpui::Entity<RootView>,
    &'a mut VisualTestContext,
    Arc<FakeProvider>,
) {
    let paths = ConfigPaths::at(dir);
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Panels and the sidebar move at once here; motion_panels tests them.
        cx.set_reduce_motion(true);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    hold_still(cx);
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    provider.add_message(domain::test_support::msg("C1", "1.000000", "hi"));
    provider.add_file(
        domain::RemoteUrl(Arc::from("https://files.example/F1/report.pdf")),
        b"pdf".to_vec(),
    );
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    (view, vcx, provider)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// The toast `n` sits just above the composer whose frame is `frame`, inside
/// `right` minus the gap, and never over it.
fn assert_docked(cx: &mut VisualTestContext, toast: &'static str, right: gpui::Pixels) {
    let space = f32::from(themes::metrics::SPACE_6);
    let b = cx.debug_bounds(toast).expect("toast painted");
    let frame = cx.debug_bounds("composer-frame").expect("composer");
    assert!(b.bottom() <= frame.top(), "never covers the composer");
    let gap = f32::from(frame.top() - b.bottom());
    assert!(
        (space..=space + 24.0).contains(&gap),
        "just above it: {gap}"
    );
    assert_eq!(f32::from(right - b.right()), space, "at the right edge");
}

#[gpui::test]
async fn a_toast_sits_at_the_bottom_right_above_the_composer(cx: &mut TestAppContext) {
    let (_dir, cx) = window(cx);
    draw(cx);
    assert!(cx.debug_bounds("toast-0").is_none());
    cx.update(|_, cx| {
        Toasts::push(cx, Toast::new(ToastKind::Info, "Link copied"));
    });
    draw(cx);
    let right = cx.update(|w, _| w.viewport_size().width);
    assert_docked(cx, "toast-0", right);
    let rail = cx.debug_bounds("workspace-rail").expect("rail");
    let b = cx.debug_bounds("toast-0").unwrap();
    assert!(b.left() >= rail.right());
}

#[gpui::test]
async fn toasts_follow_the_composer_as_it_grows_and_stack_upward(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = window_in(cx, dir.path());
    cx.update(|_, cx| {
        Toasts::push(cx, Toast::new(ToastKind::Info, "one"));
        Toasts::push(cx, Toast::new(ToastKind::Info, "two"));
    });
    draw(cx);
    let (first, second) = (
        cx.debug_bounds("toast-0").unwrap(),
        cx.debug_bounds("toast-1").unwrap(),
    );
    assert!(first.bottom() <= second.top(), "the newest is lowest");
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    let before = cx.debug_bounds("composer-frame").unwrap().top();
    composer.update(cx, |c, cx| c.set_text("a\nb\nc\nd\ne".into(), cx));
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("composer-frame").unwrap().top() < before);
    let right = cx.update(|w, _| w.viewport_size().width);
    assert_docked(cx, "toast-1", right);
}

#[gpui::test]
async fn a_toast_stays_out_of_the_thread_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = window_in(cx, dir.path());
    let root = domain::MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    cx.update(|window, cx| {
        view.update(cx, |v, cx| v.open_thread_panel(root, window, cx));
        Toasts::push(cx, Toast::new(ToastKind::Info, "Link copied"));
    });
    draw(cx);
    let side = cx.debug_bounds("side-panel").expect("thread panel");
    let b = cx.debug_bounds("toast-0").expect("toast painted");
    assert_eq!(side.left() - b.right(), themes::metrics::SPACE_6);
}

#[gpui::test]
async fn a_saved_file_is_a_toast_with_show_in_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = window_in(cx, dir.path());
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    let url = domain::RemoteUrl(Arc::from("https://files.example/F1/report.pdf"));
    session.update(cx, |s, _| s.set_download_dir(dir.path().to_path_buf()));
    let file = domain::FileRef {
        id: domain::FileId(Arc::from("F1")),
        name: Arc::from("report.pdf"),
        title: None,
        mime: Arc::from("application/pdf"),
        size: 3,
        kind: domain::FileKind::Pdf,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: Some(url),
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: domain::ProviderExt::none(),
    };
    session.update(cx, |s, cx| s.download(&file, cx));
    draw(cx);
    let stack = cx.update(|window, cx| Toasts::host(window, cx));
    let titles: Vec<String> = stack.read_with(cx, |s, _| {
        s.visible().iter().map(|t| t.title.to_string()).collect()
    });
    assert_eq!(titles.len(), 1);
    assert!(titles[0].contains("report.pdf"), "{titles:?}");
    assert!(
        cx.debug_bounds("toast-action-0").is_some(),
        "Show in folder"
    );
    assert!(cx.debug_bounds("toast-dismiss-0").is_some(), "Dismiss");
}

#[gpui::test]
async fn the_action_runs_and_the_toast_goes(cx: &mut TestAppContext) {
    let (_dir, cx) = window(cx);
    let ran = Rc::new(Cell::new(0));
    let r = ran.clone();
    cx.update(|_, cx| {
        Toasts::push(
            cx,
            Toast::new(ToastKind::Success, "Done").action("Undo", move |_| r.set(r.get() + 1)),
        );
    });
    draw(cx);
    let b = cx.debug_bounds("toast-action-0").expect("action painted");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    draw(cx);
    assert_eq!(ran.get(), 1);
    assert!(cx.debug_bounds("toast-0").is_none());
}

#[gpui::test]
async fn a_toast_leaves_on_its_own(cx: &mut TestAppContext) {
    let (_dir, cx) = window(cx);
    cx.update(|_, cx| {
        Toasts::push(
            cx,
            Toast::new(ToastKind::Info, "Saved").timeout(Duration::from_secs(5)),
        );
    });
    draw(cx);
    assert!(cx.debug_bounds("toast-0").is_some());
    cx.executor().advance_clock(Duration::from_secs(6));
    draw(cx);
    assert!(cx.debug_bounds("toast-0").is_none());
}

#[gpui::test]
async fn at_most_the_cap_is_painted(cx: &mut TestAppContext) {
    let (_dir, cx) = window(cx);
    cx.update(|_, cx| {
        for i in 0..components::MAX_VISIBLE_TOASTS + 3 {
            Toasts::push(cx, Toast::new(ToastKind::Info, format!("n{i}")));
        }
    });
    draw(cx);
    let names = [
        "toast-0", "toast-1", "toast-2", "toast-3", "toast-4", "toast-5", "toast-6",
    ];
    assert!(names.len() >= components::MAX_VISIBLE_TOASTS + 3);
    let painted = names
        .iter()
        .filter(|n| cx.debug_bounds(n).is_some())
        .count();
    assert_eq!(painted, components::MAX_VISIBLE_TOASTS);
}

#[gpui::test]
async fn copy_link_in_a_popout_toasts_in_the_popout(cx: &mut TestAppContext) {
    use parla::root_view::Phase;
    use parla::window_state::PopOutTarget;
    use parla::workspaces::WorkspacesHandle;

    let e = support::env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path().join("config"));
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Panels and the sidebar move at once here; motion_panels tests them.
        cx.set_reduce_motion(true);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    hold_still(cx);
    let w = support::workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, main) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    support::settle(main);
    view.read_with(main, |v, _| assert_eq!(*v.phase(), Phase::Ready));
    let target = PopOutTarget::conversation(e.providers[0].workspace().clone(), cid("D1"));
    main.update(|_, cx| parla::popout::open(target, cx));
    let handle = support::last_popout(main);
    support::settle(main);
    let (timeline, pop_stack) = main.update(|_, cx| {
        handle
            .update(cx, |v, window, cx| {
                window.activate_window();
                (v.timeline().unwrap(), components::Toasts::host(window, cx))
            })
            .unwrap()
    });
    let main_stack = main.update(|window, cx| components::Toasts::host(window, cx));
    assert_ne!(pop_stack, main_stack);
    let id = domain::MessageId {
        conversation: cid("D1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    main.update(|_, cx| timeline.update(cx, |t, cx| assert!(t.copy_link(&id, cx))));
    let titles = |s: &gpui::Entity<components::ToastStack>, cx: &mut VisualTestContext| {
        s.read_with(cx, |s, _| {
            s.visible()
                .iter()
                .map(|t| t.title.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(titles(&pop_stack, main), ["Link copied"]);
    assert!(titles(&main_stack, main).is_empty());
    let mut pop = VisualTestContext::from_window(handle.into(), main);
    draw(&mut pop);
    let right = pop.update(|w, _| w.viewport_size().width);
    assert_docked(&mut pop, "toast-0", right);
}

#[gpui::test]
async fn a_toast_in_a_thread_popout_sits_above_its_composer(cx: &mut TestAppContext) {
    use parla::window_state::PopOutTarget;
    use parla::workspaces::WorkspacesHandle;

    let e = support::env(cx, "{}");
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path().join("config"));
    std::fs::create_dir_all(dir.path().join("config")).unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, paths));
    hold_still(cx);
    let w = support::workspaces(cx, &e);
    cx.update(|cx| {
        cx.set_global(parla::removal::AppDirs {
            data: dir.path().join("data"),
            cache: dir.path().join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (_view, main) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    support::settle(main);
    let target = PopOutTarget::thread(
        e.providers[0].workspace().clone(),
        cid("D1"),
        domain::MessageTs("1.000000".into()),
    );
    main.update(|_, cx| parla::popout::open(target, cx));
    let handle = support::last_popout(main);
    support::settle(main);
    main.update(|_, cx| {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .unwrap()
    });
    let mut pop = VisualTestContext::from_window(handle.into(), main);
    draw(&mut pop);
    pop.update(|_, cx| {
        Toasts::push(cx, Toast::new(ToastKind::Info, "Link copied"));
    });
    draw(&mut pop);
    let right = pop.update(|w, _| w.viewport_size().width);
    assert_docked(&mut pop, "toast-0", right);
}

/// Shows, or puts away, the card an installed update floats bottom right.
fn update_card(cx: &mut VisualTestContext, shown: bool) {
    cx.update(|_, cx| {
        let notice = shown.then(|| {
            parla::updates::notice_for(
                cx,
                &semver::Version::new(0, 6, 0),
                &url::Url::parse("https://example.test/releases/v0.6.0").unwrap(),
                parla::updates::UpdatePhase::Ready,
                true,
                None,
            )
        });
        cx.global_mut::<parla::toast::ConfigBanner>().update = notice;
        cx.refresh_windows();
    });
    // One frame measures the card, the next places the toasts.
    draw(cx);
    draw(cx);
}

#[gpui::test]
async fn toasts_stack_above_the_update_card(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_view, cx) = window_in(cx, dir.path());
    cx.update(|_, cx| {
        Toasts::push(cx, Toast::new(ToastKind::Info, "Link copied"));
    });
    draw(cx);
    let plain = cx.debug_bounds("toast-0").expect("toast painted");

    update_card(cx, true);
    let card = cx.debug_bounds("update-ready-card").expect("the card");
    let b = cx.debug_bounds("toast-0").expect("toast painted");
    assert!(b.bottom() <= card.top(), "above the card: {b:?} {card:?}");
    let frame = cx.debug_bounds("composer-frame").expect("composer");
    assert!(b.bottom() <= frame.top(), "never covers the composer");
    assert_eq!(b.right(), plain.right(), "still at the right edge");

    update_card(cx, false);
    assert_eq!(cx.debug_bounds("toast-0").unwrap(), plain);
}

#[gpui::test]
async fn with_no_composer_a_toast_keeps_a_gap_above_the_bottom_edge(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = window_in(cx, dir.path());
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.open_aggregate(components::AggregateKind::Unreads, window, cx)
        });
        Toasts::push(cx, Toast::new(ToastKind::Info, "Link copied"));
    });
    draw(cx);
    assert!(cx.debug_bounds("composer-frame").is_none(), "no composer");
    let size = cx.update(|w, _| w.viewport_size());
    let b = cx.debug_bounds("toast-0").expect("toast painted");
    assert_eq!(size.height - b.bottom(), themes::metrics::SPACE_6);
    assert_eq!(size.width - b.right(), themes::metrics::SPACE_6);
}

fn push_tall_toasts(cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        for n in ["one", "two", "three"] {
            Toasts::push(
                cx,
                Toast::new(ToastKind::Error, n).detail("long ".repeat(30)),
            );
        }
    });
    draw(cx);
}

#[gpui::test]
async fn the_reaction_picker_is_over_the_toasts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx, provider) = window_with(cx, dir.path());
    let timeline = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    let id = domain::MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("1.000000".into()),
    };
    push_tall_toasts(cx);
    cx.update(|window, cx| timeline.update(cx, |t, cx| t.open_picker(id, window, cx)));
    draw(cx);
    let toasts: Vec<_> = ["toast-0", "toast-1", "toast-2"]
        .into_iter()
        .filter_map(|t| cx.debug_bounds(t))
        .collect();
    let cell = (0..200)
        .filter_map(|i| cx.debug_bounds(Box::leak(format!("picker-cell-{i}").into_boxed_str())))
        .find(|c| toasts.iter().any(|t| t.contains(&c.center())))
        .expect("a picker cell under a toast");
    cx.simulate_click(cell.center(), gpui::Modifiers::none());
    draw(cx);
    assert!(
        provider
            .calls()
            .iter()
            .any(|c| matches!(c, domain::test_support::Call::React { .. })),
        "the click picked the emoji"
    );
}

#[gpui::test]
async fn a_dialog_is_over_the_toasts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = window_in(cx, dir.path());
    cx.update(|_, cx| {
        Toasts::push(cx, Toast::new(ToastKind::Error, "one"));
    });
    draw(cx);
    let dismiss = cx.debug_bounds("toast-dismiss-0").expect("the toast");
    cx.update(|window, cx| view.update(cx, |v, cx| v.open_quick_switcher(window, cx)));
    draw(cx);
    assert!(cx.debug_bounds("quick-switcher").is_some(), "the switcher");
    cx.simulate_click(dismiss.center(), gpui::Modifiers::none());
    draw(cx);
    assert!(
        cx.debug_bounds("toast-0").is_some(),
        "the scrim took the click"
    );
}
