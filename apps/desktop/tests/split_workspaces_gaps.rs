//! Split panes of several workspaces when one of them signs in again, goes
//! or has no session: the other panes stay, and what is asked for goes to the
//! workspace it belongs to.

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, ConversationKind, MessageId, ProviderError};
use gpui::{Entity, TestAppContext, VisualTestContext, WindowHandle};
use parla::root_view::{Pane, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::{Workspaces, WorkspacesHandle};
use settings::{ConfigPaths, WorkspaceKey};

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };
const CLOSE: &str = if MAC { "cmd-w" } else { "ctrl-w" };
const SWITCHER: &str = if MAC { "cmd-k" } else { "ctrl-k" };
const FOCUS_LEFT: &str = if MAC { "cmd-alt-left" } else { "ctrl-alt-left" };
const FOCUS_RIGHT: &str = if MAC {
    "cmd-alt-right"
} else {
    "ctrl-alt-right"
};

struct Two {
    e: Env,
    _dir: tempfile::TempDir,
    w: Entity<Workspaces>,
    window: WindowHandle<RootView>,
}

/// Workspaces w1..w3, each with a direct message `D1` that holds one message:
/// the same ids in all of them. w1's is in the left pane, w2's in the focused
/// right one.
fn two_panes(cx: &mut TestAppContext, factory: FakeFactory) -> Two {
    let providers: Vec<Arc<FakeProvider>> = ["w1", "w2", "w3"]
        .iter()
        .map(|id| {
            let caps = Capabilities {
                open_direct: true,
                ..Default::default()
            };
            let p = Arc::new(FakeProvider::new(id, uid("u1")).with_capabilities(caps));
            let mut dm = conv("D1", "");
            dm.kind = ConversationKind::Direct;
            dm.peer = Some(uid("u2"));
            p.add_conversation(dm);
            p.add_member(member("u1", "Me"));
            p.add_member(member("u2", "Ana"));
            // Nobody has written to these yet.
            if *id == "w1" {
                p.add_member(member("u5", "Dora"));
            }
            if *id == "w3" {
                p.add_member(member("u4", "Cleo"));
            }
            p.add_message(msg("D1", "1.000000", "hi"));
            p
        })
        .collect();
    let e = env_with_factory(cx, "{}", providers, factory);
    let dir = tempfile::tempdir().unwrap();
    let w = workspaces(cx, &e);
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let paths = ConfigPaths::at(&config);
    let (data, cache) = (dir.path().join("data"), dir.path().join("cache"));
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs { data, cache });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let registry = e.registry.clone();
    let window = cx.add_window(move |window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces_on(&registry, w, Some(key("w1")), window, cx)
    });
    settle(cx);
    let t = Two {
        e,
        _dir: dir,
        w,
        window,
    };
    window
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    open(cx, &t, "w1");
    window
        .update(cx, |v, window, cx| v.focus_pane(Pane::Composer, window, cx))
        .unwrap();
    settle(cx);
    keys(cx, &t, SPLIT_RIGHT);
    keys(cx, &t, "escape");
    switch(cx, &t, "w2");
    open(cx, &t, "w2");
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
    t
}

/// [`two_panes`] where w3 cannot start.
fn two_panes_w3_offline(cx: &mut TestAppContext) -> Two {
    let offline = ProviderError::Network("offline".into());
    two_panes(
        cx,
        FakeFactory::default().with_start_error(key("w3"), offline),
    )
}

fn vcx(cx: &mut TestAppContext, t: &Two) -> VisualTestContext {
    VisualTestContext::from_window(t.window.into(), cx)
}

fn keys(cx: &mut TestAppContext, t: &Two, keystrokes: &str) {
    vcx(cx, t).simulate_keystrokes(keystrokes);
    settle(cx);
}

/// A rail click in the window.
fn switch(cx: &mut TestAppContext, t: &Two, id: &str) {
    let window = t.window.window_id();
    t.w.update(cx, |w, cx| w.activate_in(Some(window), &key(id), cx));
    settle(cx);
}

fn session(cx: &mut TestAppContext, t: &Two, id: &str) -> Option<Entity<WorkspaceSession>> {
    t.w.read_with(cx, |w, _| w.session(&key(id)))
}

fn open(cx: &mut TestAppContext, t: &Two, id: &str) {
    let session = session(cx, t, id).expect("the workspace has a session");
    session.update(cx, |s, cx| s.open(cid("D1"), cx));
    settle(cx);
}

/// The workspace whose live session the focused pane shows, if any.
fn shown(cx: &mut TestAppContext, t: &Two) -> Option<&'static str> {
    let shown = t
        .window
        .update(cx, |v, _, _| v.session().cloned())
        .unwrap()?;
    let live = ["w1", "w2", "w3"]
        .into_iter()
        .find(|id| session(cx, t, id).as_ref() == Some(&shown));
    Some(live.expect("the pane keeps a dead session"))
}

fn contents(cx: &mut TestAppContext, t: &Two) -> Vec<String> {
    t.window
        .update(cx, |v, _, cx| v.split_contents(cx))
        .unwrap()
}

fn focused_pane(cx: &mut TestAppContext, t: &Two) -> Option<usize> {
    t.window
        .update(cx, |v, window, cx| {
            v.split_focus_handles(cx)
                .iter()
                .position(|h| h.contains_focused(window, cx))
        })
        .unwrap()
}

/// The right pane has the focus, shows w3, which has no session, and says so;
/// the left one kept its conversation.
#[track_caller]
fn assert_waits_for_w3(cx: &mut TestAppContext, t: &Two) {
    let window = t.window.window_id();
    assert_eq!(
        t.w.read_with(cx, |w, _| w.shown_in(window).cloned()),
        Some(key("w3"))
    );
    assert_eq!(contents(cx, t), ["D1", "empty"]);
    assert_eq!(focused_pane(cx, t), Some(1));
    let mut vcx = vcx(cx, t);
    let pane = vcx.debug_bounds("pane-1").expect("a right pane");
    let strip = vcx.debug_bounds("error-banner").expect("it says so");
    assert!(pane.contains(&strip.center()));
}

fn message() -> MessageId {
    msg("D1", "1.000000", "").id
}

/// The user moved to another pane while the sign-in window was open.
#[gpui::test]
async fn signing_in_again_beside_keeps_every_pane(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    let (old, other) = (session(cx, &t, "w1"), session(cx, &t, "w2"));
    t.w.update(cx, |w, cx| w.adopt(key("w1"), cx));
    settle(cx);
    assert_ne!(session(cx, &t, "w1"), old, "a new session");
    assert_eq!(contents(cx, &t), ["D1", "D1"], "no pane closed");
    assert_eq!(focused_pane(cx, &t), Some(0), "the pane of w1 is shown");
    assert_eq!(shown(cx, &t), Some("w1"));
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(shown(cx, &t), Some("w2"));
    assert_eq!(session(cx, &t, "w2"), other);
    assert_eq!(contents(cx, &t), ["D1", "D1"]);
}

/// With no third workspace to show, the pane of the one that stays takes the
/// focus from the pane of the one being removed.
#[gpui::test]
async fn a_failed_removal_leaves_no_pane_on_a_dead_session(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    let task = t.w.update(cx, |w, cx| w.remove(&key("w3"), cx));
    task.await.unwrap();
    settle(cx);
    assert_eq!(contents(cx, &t), ["D1", "D1"]);

    t.e.refusals.refuse(key("w2"));
    let task = t.w.update(cx, |w, cx| w.remove(&key("w2"), cx));
    assert_eq!(contents(cx, &t), ["D1"], "its pane goes with its session");
    assert!(task.await.is_err(), "the refusal is reported");
    settle(cx);
    assert!(session(cx, &t, "w2").is_some(), "it runs again");
    assert_eq!(contents(cx, &t), ["D1"]);
    assert_eq!(shown(cx, &t), Some("w1"));
}

#[gpui::test]
async fn a_failed_removal_beside_leaves_no_pane_on_a_dead_session(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    t.e.refusals.refuse(key("w1"));
    let task = t.w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    assert_eq!(contents(cx, &t), ["D1"], "its pane goes with its session");
    assert!(task.await.is_err(), "the refusal is reported");
    settle(cx);
    assert_eq!(contents(cx, &t), ["D1"]);
    assert_eq!(shown(cx, &t), Some("w2"));
}

#[gpui::test]
async fn the_switcher_opens_from_a_pane_without_a_session(cx: &mut TestAppContext) {
    let t = two_panes_w3_offline(cx);
    let is_open = |cx: &mut TestAppContext, t: &Two| {
        t.window
            .update(cx, |v, _, _| v.quick_switcher().is_some())
            .unwrap()
    };
    switch(cx, &t, "w3");
    assert_waits_for_w3(cx, &t);
    keys(cx, &t, SWITCHER);
    assert!(is_open(cx, &t));
    keys(cx, &t, "escape");
    assert!(!is_open(cx, &t));
    assert_waits_for_w3(cx, &t);

    // What it offers opens: here the direct message the left pane shows.
    keys(cx, &t, SWITCHER);
    vcx(cx, &t).simulate_input("Ana");
    settle(cx);
    keys(cx, &t, "enter");
    assert!(!is_open(cx, &t));
    assert!(shown(cx, &t).is_some(), "a workspace with a session");
}

#[gpui::test]
async fn a_conversation_without_a_session_makes_the_pane_wait(cx: &mut TestAppContext) {
    let t = two_panes_w3_offline(cx);
    t.window
        .update(cx, |v, window, cx| {
            v.navigate(key("w3"), cid("D1"), None, window, cx)
        })
        .unwrap();
    settle(cx);
    assert_waits_for_w3(cx, &t);
}

#[gpui::test]
async fn a_thread_without_a_session_makes_the_pane_wait(cx: &mut TestAppContext) {
    let t = two_panes_w3_offline(cx);
    t.window
        .update(cx, |v, window, cx| {
            v.navigate_thread(key("w3"), message(), None, window, cx)
        })
        .unwrap();
    settle(cx);
    assert_waits_for_w3(cx, &t);
}

fn follow(cx: &mut TestAppContext, t: &Two, ws: &WorkspaceKey, rest: &str) {
    let link = format!("parla://{}/{}/{rest}", ws.provider.0, ws.id.0);
    t.window
        .update(cx, |v, window, cx| v.open_link_url(link, window, cx))
        .unwrap();
    settle(cx);
}

#[gpui::test]
async fn a_link_without_a_session_makes_the_pane_wait(cx: &mut TestAppContext) {
    let t = two_panes_w3_offline(cx);
    follow(cx, &t, &key("w3"), "conversation/D1");
    assert_waits_for_w3(cx, &t);
}

#[gpui::test]
async fn a_thread_link_without_a_session_makes_the_pane_wait(cx: &mut TestAppContext) {
    let t = two_panes_w3_offline(cx);
    follow(cx, &t, &key("w3"), "thread/D1/1.000000");
    assert_waits_for_w3(cx, &t);
}

/// w2's `D1` is on screen while w3's, with the same ids, is asked for.
#[gpui::test]
async fn a_message_is_revealed_in_its_own_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    let timeline = |cx: &mut TestAppContext, t: &Two| {
        t.window
            .update(cx, |v, _, cx| v.timeline(cx).unwrap().clone())
            .unwrap()
    };
    let before = timeline(cx, &t);
    t.window
        .update(cx, |v, window, cx| {
            v.navigate(key("w3"), cid("D1"), Some(message()), window, cx)
        })
        .unwrap();
    settle(cx);
    assert_eq!(shown(cx, &t), Some("w3"));
    let after = timeline(cx, &t);
    assert_ne!(after, before);
    assert_eq!(
        after.read_with(cx, |t, _| t.selected().cloned()),
        Some(message())
    );
    assert_eq!(before.read_with(cx, |t, _| t.selected().cloned()), None);
}

#[gpui::test]
async fn a_new_direct_message_shows_its_own_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    keys(cx, &t, SWITCHER);
    vcx(cx, &t).simulate_input("Cleo");
    settle(cx);
    keys(cx, &t, "enter");
    let asked = t.e.providers[2].calls();
    assert!(asked.contains(&Call::OpenDirect(uid("u4"))), "{asked:?}");
    assert_eq!(shown(cx, &t), Some("w3"));
    assert_eq!(contents(cx, &t), ["D1", "dm-u4"]);
    assert_eq!(focused_pane(cx, &t), Some(1));
    keys(cx, &t, FOCUS_LEFT);
    assert_eq!(shown(cx, &t), Some("w1"), "the other pane stays");
}

/// A pane that shows the person's workspace takes the new direct message; the
/// focused pane keeps its conversation.
#[gpui::test]
async fn a_new_direct_message_goes_to_the_pane_of_its_workspace(cx: &mut TestAppContext) {
    let t = two_panes(cx, FakeFactory::default());
    keys(cx, &t, SWITCHER);
    vcx(cx, &t).simulate_input("Dora");
    settle(cx);
    keys(cx, &t, "enter");
    let asked = t.e.providers[0].calls();
    assert!(asked.contains(&Call::OpenDirect(uid("u5"))), "{asked:?}");
    assert_eq!(contents(cx, &t), ["dm-u5", "D1"]);
    assert_eq!(focused_pane(cx, &t), Some(0));
    assert_eq!(shown(cx, &t), Some("w1"));
    keys(cx, &t, FOCUS_RIGHT);
    assert_eq!(shown(cx, &t), Some("w2"), "the other pane stays");
}

/// Signing in again to a workspace that several panes show.
mod signing_in_again {
    use super::*;

    const THREAD: &str = "thread:D1/1.000000";
    const SCREEN: &str = "screen:Scheduled";

    /// What the second pane of w1 shows, next to its `D1`.
    #[derive(Clone, Copy)]
    enum Beside {
        Thread,
        Screen,
        Empty,
    }

    /// w1's `D1` and a focused pane of w1 with `beside`, in a wide window;
    /// with `other`, w2's `D1` on the right of them.
    fn panes(cx: &mut TestAppContext, beside: Beside, other: bool) -> Two {
        let t = two_panes(cx, FakeFactory::default());
        vcx(cx, &t).simulate_resize(gpui::size(gpui::px(2400.0), gpui::px(900.0)));
        settle(cx);
        if !other {
            keys(cx, &t, CLOSE);
        } else {
            keys(cx, &t, FOCUS_LEFT);
        }
        assert_eq!(shown(cx, &t), Some("w1"));
        if let Beside::Thread = beside {
            let timeline = t
                .window
                .update(cx, |v, _, cx| v.timeline(cx).unwrap().clone())
                .unwrap();
            timeline.update(cx, |_, cx| {
                cx.emit(components::TimelineEvent::OpenThreadInSplit(message()))
            });
            settle(cx);
        } else {
            keys(cx, &t, SPLIT_RIGHT);
            keys(cx, &t, "escape");
        }
        if let Beside::Screen = beside {
            t.window
                .update(cx, |v, window, cx| v.open_scheduled(window, cx))
                .unwrap();
            settle(cx);
        }
        let expected = match beside {
            Beside::Thread => THREAD,
            Beside::Screen => SCREEN,
            Beside::Empty => "empty",
        };
        assert_eq!(contents(cx, &t)[..2], ["D1", expected]);
        assert_eq!(contents(cx, &t).len(), if other { 3 } else { 2 });
        assert_eq!(focused_pane(cx, &t), Some(1));
        t
    }

    fn sign_in_again(cx: &mut TestAppContext, t: &Two) {
        let old = session(cx, t, "w1");
        t.w.update(cx, |w, cx| w.adopt(key("w1"), cx));
        settle(cx);
        assert_ne!(session(cx, t, "w1"), old, "a new session");
    }

    /// Every pane of w1, the first two, is on its new session.
    #[track_caller]
    fn assert_live(cx: &mut TestAppContext, t: &Two) {
        let before = focused_pane(cx, t);
        keys(cx, t, FOCUS_LEFT);
        keys(cx, t, FOCUS_LEFT);
        for pane in 0..2 {
            assert_eq!(focused_pane(cx, t), Some(pane));
            assert_eq!(shown(cx, t), Some("w1"), "pane {pane}");
            keys(cx, t, FOCUS_RIGHT);
        }
        if before == Some(0) {
            keys(cx, t, FOCUS_LEFT);
        }
    }

    fn type_text(cx: &mut TestAppContext, t: &Two, text: &str) {
        t.window
            .update(cx, |v, _, cx| {
                let composer = match v.thread_panel(cx) {
                    Some(panel) => panel.read(cx).composer().clone(),
                    None => v.composer(cx).unwrap().clone(),
                };
                composer.update(cx, |c, cx| c.set_text(text.into(), cx));
            })
            .unwrap();
        settle(cx);
    }

    /// What the focused pane's composer holds.
    fn typed(cx: &mut TestAppContext, t: &Two) -> String {
        t.window
            .update(cx, |v, _, cx| {
                let composer = match v.thread_panel(cx) {
                    Some(panel) => panel.read(cx).composer().clone(),
                    None => v.composer(cx).unwrap().clone(),
                };
                composer.read(cx).text(cx).to_string()
            })
            .unwrap()
    }

    fn thread_held(cx: &mut TestAppContext, t: &Two) -> bool {
        let session = session(cx, t, "w1").unwrap();
        session.read_with(cx, |s, _| s.state().threads.contains_key(&message()))
    }

    /// `D1` has the focus and `beside` is next to it.
    #[track_caller]
    fn assert_conversation_keeps(cx: &mut TestAppContext, beside: Beside, after: &str) {
        let t = panes(cx, beside, false);
        keys(cx, &t, FOCUS_LEFT);
        sign_in_again(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after]);
        assert_eq!(focused_pane(cx, &t), Some(0));
        assert_live(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after]);
    }

    #[gpui::test]
    async fn the_conversation_stays_beside_its_thread(cx: &mut TestAppContext) {
        assert_conversation_keeps(cx, Beside::Thread, THREAD);
    }

    #[gpui::test]
    async fn the_conversation_stays_beside_a_screen(cx: &mut TestAppContext) {
        assert_conversation_keeps(cx, Beside::Screen, "empty");
    }

    #[gpui::test]
    async fn the_conversation_stays_beside_an_empty_pane(cx: &mut TestAppContext) {
        assert_conversation_keeps(cx, Beside::Empty, "empty");
    }

    /// `beside` has the focus and `D1` is next to it.
    #[track_caller]
    fn assert_focused_keeps(cx: &mut TestAppContext, beside: Beside, after: &str) {
        let t = panes(cx, beside, false);
        sign_in_again(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after]);
        assert_eq!(focused_pane(cx, &t), Some(1));
        assert_live(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after]);
    }

    #[gpui::test]
    async fn a_focused_thread_stays(cx: &mut TestAppContext) {
        assert_focused_keeps(cx, Beside::Thread, THREAD);
    }

    #[gpui::test]
    async fn a_focused_screen_gives_way(cx: &mut TestAppContext) {
        assert_focused_keeps(cx, Beside::Screen, "empty");
    }

    #[gpui::test]
    async fn a_focused_empty_pane_stays_empty(cx: &mut TestAppContext) {
        assert_focused_keeps(cx, Beside::Empty, "empty");
    }

    /// The focus is in a pane of w2.
    #[track_caller]
    fn assert_all_keep(cx: &mut TestAppContext, beside: Beside, after: &str) {
        let t = panes(cx, beside, true);
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(shown(cx, &t), Some("w2"));
        sign_in_again(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after, "D1"]);
        assert_eq!(focused_pane(cx, &t), Some(0), "a pane of w1");
        assert_live(cx, &t);
        assert_eq!(contents(cx, &t), ["D1", after, "D1"]);
        keys(cx, &t, FOCUS_RIGHT);
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(shown(cx, &t), Some("w2"));
    }

    #[gpui::test]
    async fn a_thread_and_its_conversation_stay_from_another_workspace(cx: &mut TestAppContext) {
        assert_all_keep(cx, Beside::Thread, THREAD);
    }

    #[gpui::test]
    async fn a_screen_is_no_second_copy_from_another_workspace(cx: &mut TestAppContext) {
        assert_all_keep(cx, Beside::Screen, "empty");
    }

    /// The only pane of w1 is empty: the focus goes there, and the focused
    /// pane of w2 is not taken for it.
    #[gpui::test]
    async fn an_empty_pane_alone_takes_the_focus(cx: &mut TestAppContext) {
        let t = panes(cx, Beside::Empty, true);
        keys(cx, &t, FOCUS_LEFT);
        keys(cx, &t, CLOSE);
        assert_eq!(contents(cx, &t), ["empty", "D1"]);
        if shown(cx, &t) == Some("w1") {
            keys(cx, &t, FOCUS_RIGHT);
        }
        assert_eq!(shown(cx, &t), Some("w2"));
        sign_in_again(cx, &t);
        assert_eq!(contents(cx, &t), ["empty", "D1"]);
        assert_eq!(focused_pane(cx, &t), Some(0));
        assert_eq!(shown(cx, &t), Some("w1"));
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(shown(cx, &t), Some("w2"));
    }

    /// The replies are held by the new session, and by nothing once closed.
    #[gpui::test]
    async fn a_reopened_thread_closes_like_any_other(cx: &mut TestAppContext) {
        let t = panes(cx, Beside::Thread, false);
        keys(cx, &t, FOCUS_LEFT);
        sign_in_again(cx, &t);
        assert!(thread_held(cx, &t));
        keys(cx, &t, FOCUS_RIGHT);
        keys(cx, &t, CLOSE);
        assert_eq!(contents(cx, &t), ["D1"]);
        assert!(!thread_held(cx, &t));
    }

    #[gpui::test]
    async fn unsent_text_stays_in_panes_without_the_focus(cx: &mut TestAppContext) {
        let t = panes(cx, Beside::Thread, true);
        type_text(cx, &t, "a reply");
        keys(cx, &t, FOCUS_LEFT);
        type_text(cx, &t, "half a thought");
        keys(cx, &t, FOCUS_RIGHT);
        keys(cx, &t, FOCUS_RIGHT);
        type_text(cx, &t, "for w2");
        assert_eq!(shown(cx, &t), Some("w2"));
        sign_in_again(cx, &t);
        assert_eq!(focused_pane(cx, &t), Some(0));
        assert_eq!(typed(cx, &t), "half a thought");
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(contents(cx, &t)[1], THREAD);
        assert_eq!(typed(cx, &t), "a reply");
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(typed(cx, &t), "for w2");
    }

    #[gpui::test]
    async fn unsent_text_stays_in_the_focused_pane(cx: &mut TestAppContext) {
        let t = panes(cx, Beside::Thread, false);
        type_text(cx, &t, "a reply");
        keys(cx, &t, FOCUS_LEFT);
        type_text(cx, &t, "half a thought");
        sign_in_again(cx, &t);
        assert_eq!(typed(cx, &t), "half a thought");
        keys(cx, &t, FOCUS_RIGHT);
        assert_eq!(contents(cx, &t)[1], THREAD);
        assert_eq!(typed(cx, &t), "a reply");
    }
}
