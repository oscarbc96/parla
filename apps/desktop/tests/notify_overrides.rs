//! Settings, Notifications: the per-conversation overrides table reads the
//! levels and sounds the bell menu writes and edits them through the same
//! session calls (one source of truth), and the default sound's tiles pick
//! and preview the sound.

use std::cell::RefCell;
use std::rc::Rc;

use components::NotifyControls as _;
use domain::test_support::cid;
use domain::{ConversationPrefs, NotifyExtras, NotifyLevel};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use parla::notifications::{NoopNotifier, Notifications};
use parla::session::WorkspaceSession;
use parla::settings_window::Page;
use settings::WorkspaceKey;

use crate::support;

/// Three running workspaces (`w1..w3`, each with the DM `D1`) behind the
/// main window.
fn running(cx: &mut TestAppContext) -> (support::Env, Entity<parla::root_view::RootView>) {
    let e = support::env(cx, "{}");
    let r = e.registry.clone();
    let st: std::sync::Arc<dyn store::Store> = std::sync::Arc::new(store::MemoryStore::default());
    let (root, rcx) =
        cx.add_window_view(|window, cx| parla::root_view::RootView::new(&r, st, window, cx));
    let w = rcx.update(|_, cx| cx.global::<parla::workspaces::WorkspacesHandle>().0.clone());
    support::settle_visual_until(rcx, move |rcx| {
        w.read_with(rcx, |w, cx| {
            w.ready_to_lock(cx) && w.sessions().count() == 3
        })
    });
    (e, root)
}

fn session(vcx: &mut VisualTestContext, id: &str) -> Entity<WorkspaceSession> {
    let key = WorkspaceKey::new("fake", id);
    vcx.update(|_, cx| {
        cx.global::<parla::workspaces::WorkspacesHandle>()
            .0
            .read(cx)
            .session(&key)
            .expect("the workspace runs")
    })
}

fn open<'a>(cx: &'a mut TestAppContext, e: &support::Env) -> &'a mut VisualTestContext {
    let path = e.config.join("settings.json");
    let (_view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Notifications)
    });
    // Tall enough for both sound pickers to be on screen.
    vcx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(2600.0)));
    settle(vcx);
    vcx
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..30 {
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn drawn(vcx: &mut VisualTestContext, id: &str) -> bool {
    vcx.debug_bounds(Box::leak(id.to_string().into_boxed_str()))
        .is_some()
}

fn click(vcx: &mut VisualTestContext, id: &str) {
    let b = vcx
        .debug_bounds(Box::leak(id.to_string().into_boxed_str()))
        .unwrap_or_else(|| panic!("{id} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    settle(vcx);
}

fn prefs(vcx: &mut VisualTestContext, s: &Entity<WorkspaceSession>) -> ConversationPrefs {
    s.read_with(vcx, |s, _| s.conversation_prefs(&cid("D1")))
}

fn extras(vcx: &mut VisualTestContext, s: &Entity<WorkspaceSession>) -> NotifyExtras {
    s.read_with(vcx, |s, _| s.notify_extras(&cid("D1")))
}

#[gpui::test]
async fn no_override_shows_the_empty_state(cx: &mut TestAppContext) {
    let (e, _root) = running(cx);
    let vcx = open(cx, &e);
    assert!(drawn(vcx, "settings-overrides-empty"));
    assert!(!drawn(vcx, "settings-override-0"));
}

#[gpui::test]
async fn the_table_lists_what_the_bell_menu_set_and_edits_it_back(cx: &mut TestAppContext) {
    let (e, _root) = running(cx);
    let vcx = open(cx, &e);
    let w2 = session(vcx, "w2");
    // The bell menu's write.
    vcx.update(|_, cx| {
        w2.update(cx, |s, cx| {
            s.set_conversation_prefs(
                cid("D1"),
                ConversationPrefs {
                    level: NotifyLevel::Mentions,
                    muted: false,
                },
                cx,
            )
        })
    });
    settle(vcx);
    assert!(drawn(vcx, "settings-override-0"), "the new override shows");
    assert!(!drawn(vcx, "settings-override-1"), "only w2's DM has one");
    assert!(!drawn(vcx, "settings-overrides-empty"));

    // The Notify pill's menu writes the level the bell menu reads.
    click(vcx, "settings-override-0-notify");
    assert!(drawn(vcx, "settings-override-0-notify-list"));
    click(vcx, "settings-override-0-notify-nothing");
    assert_eq!(prefs(vcx, &w2).level, NotifyLevel::Nothing);
    assert!(
        !drawn(vcx, "settings-override-0-notify-list"),
        "a pick closes it"
    );
    click(vcx, "settings-override-0-notify");
    click(vcx, "settings-override-0-notify-muted");
    assert!(prefs(vcx, &w2).muted);

    // The Sound pill: None silences the conversation, the sound brings it back.
    click(vcx, "settings-override-0-sound");
    click(vcx, "settings-override-0-sound-none");
    assert!(extras(vcx, &w2).sound_off);
    click(vcx, "settings-override-0-sound");
    click(vcx, "settings-override-0-sound-subtle");
    assert!(!extras(vcx, &w2).sound_off);

    // Remove goes back to the defaults: the row and the bell's marks go.
    click(vcx, "settings-override-0-sound");
    click(vcx, "settings-override-0-sound-none");
    click(vcx, "settings-override-0-remove");
    assert_eq!(prefs(vcx, &w2), ConversationPrefs::default());
    assert_eq!(extras(vcx, &w2), NotifyExtras::default());
    assert!(drawn(vcx, "settings-overrides-empty"));
    // The other workspaces were never touched.
    let w1 = session(vcx, "w1");
    assert_eq!(prefs(vcx, &w1), ConversationPrefs::default());
}

#[gpui::test]
async fn a_sound_only_override_is_listed(cx: &mut TestAppContext) {
    let (e, _root) = running(cx);
    let vcx = open(cx, &e);
    let w1 = session(vcx, "w1");
    vcx.update(|_, cx| {
        w1.update(cx, |s, cx| {
            s.set_notify_extras(
                cid("D1"),
                NotifyExtras {
                    sound_off: true,
                    ..Default::default()
                },
                cx,
            )
        })
    });
    settle(vcx);
    assert!(drawn(vcx, "settings-override-0"));
}

#[derive(Clone, Default)]
struct Plays(Rc<RefCell<usize>>, Rc<RefCell<Vec<String>>>);

impl parla::notifications::NotificationSound for Plays {
    fn play(&self, id: &str) {
        *self.0.borrow_mut() += 1;
        self.1.borrow_mut().push(id.to_string());
    }
}

#[gpui::test]
async fn sound_tiles_pick_the_sound_and_play_only_on_a_press(cx: &mut TestAppContext) {
    let (e, _root) = running(cx);
    let plays = Plays::default();
    let p = plays.clone();
    cx.update(|cx| {
        Notifications::new(Rc::new(NoopNotifier))
            .with_sound(Rc::new(p))
            .install(cx)
    });
    let vcx = open(cx, &e);
    assert_eq!(*plays.0.borrow(), 0, "no sound plays on its own");
    click(vcx, "settings-sound-play-subtle");
    click(vcx, "settings-sound-play-glass");
    click(vcx, "settings-mention-sound-play-spark");
    assert_eq!(
        *plays.1.borrow(),
        ["subtle", "glass", "spark"],
        "each play button previews its own sound, once per press"
    );

    let stored = |e: &support::Env| {
        let paths = settings::ConfigPaths::at(&e.config);
        let s = settings::SettingsStore::load(paths).current().clone();
        (s.notifications.sound, s.notifications.mention_sound)
    };
    click(vcx, "settings-sound-none");
    assert_eq!(stored(&e), ("none".into(), "subtle".into()));
    click(vcx, "settings-sound-pop");
    assert_eq!(stored(&e), ("pop".into(), "subtle".into()));
    click(vcx, "settings-mention-sound-drop");
    assert_eq!(stored(&e), ("pop".into(), "drop".into()));
    click(vcx, "settings-mention-sound-none");
    assert_eq!(stored(&e), ("pop".into(), "none".into()));
    assert_eq!(plays.1.borrow().len(), 3, "picking a tile does not play it");
    assert!(
        vcx.debug_bounds("settings-mention-sound-play-none")
            .is_none(),
        "None has no play button"
    );
}

#[gpui::test]
async fn an_unknown_stored_sound_still_draws_every_tile(cx: &mut TestAppContext) {
    let e = support::env(
        cx,
        r#"{"notifications":{"sound":"gone","mention_sound":"gone"}}"#,
    );
    let vcx = open(cx, &e);
    for id in ["subtle", "pop", "drop", "glass", "duet", "spark", "none"] {
        for prefix in ["settings-sound", "settings-mention-sound"] {
            let sel = format!("{prefix}-{id}");
            assert!(
                vcx.debug_bounds(Box::leak(sel.clone().into_boxed_str()))
                    .is_some(),
                "{sel} is drawn"
            );
        }
    }
}

#[gpui::test]
async fn the_play_button_is_a_tab_stop_and_enter_and_space_play(cx: &mut TestAppContext) {
    let (e, _root) = running(cx);
    let plays = Plays::default();
    let p = plays.clone();
    cx.update(|cx| {
        Notifications::new(Rc::new(NoopNotifier))
            .with_sound(Rc::new(p))
            .install(cx)
    });
    let vcx = open(cx, &e);
    // The Subtle tile takes the focus on a press; the next tab stop is its
    // play button.
    click(vcx, "settings-sound-subtle");
    assert_eq!(*plays.0.borrow(), 0, "picking does not play");
    vcx.simulate_keystrokes("tab enter");
    assert_eq!(*plays.0.borrow(), 1, "Enter on the play button plays");
    vcx.simulate_keystrokes("space");
    assert_eq!(*plays.0.borrow(), 2, "Space plays again (a restart)");
}
