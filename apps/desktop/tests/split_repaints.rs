//! Split panes repaint alone (`docs/design/split-panes.md`, "Performance and
//! memory"): a message in one pane's conversation draws that pane's timeline
//! and none of the others.

use std::sync::Arc;

use crate::support::*;
use components::Timeline;
use domain::test_support::{FakeProvider, cid, conv, member, mid, uid};
use domain::{Capabilities, EmojiRef, Message, ProviderEvent};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::root_view::{Pane, Phase, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::WorkspacesHandle;

const MAC: bool = cfg!(target_os = "macos");
const SPLIT_RIGHT: &str = if MAC { "cmd-d" } else { "ctrl-alt-d" };

type Panes = Vec<Entity<Timeline<WorkspaceSession>>>;

/// C1 on the left and C2 on the right, the right one focused.
fn start(cx: &mut TestAppContext) -> (Env, Panes, &mut VisualTestContext) {
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities::default()));
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Other"));
    p.add_message(message("C1", "1.000000", "one"));
    p.add_message(message("C2", "1.000000", "two"));
    let e = env_with(cx, "{}", vec![p]);
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    view.read_with(cxv, |v, _| assert_eq!(*v.phase(), Phase::Ready));
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(ProviderEvent::Connected { reconnect: false });
    session.update(cxv, |s, cx| s.open(cid("C1"), cx));
    settle(cxv);
    view.update_in(cxv, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    cxv.run_until_parked();
    cxv.simulate_keystrokes(SPLIT_RIGHT);
    cxv.run_until_parked();
    cxv.simulate_keystrokes("escape");
    session.update(cxv, |s, cx| s.open(cid("C2"), cx));
    settle_until(cxv, |cx| {
        session.read_with(cx, |s, _| {
            !components::TimelineSource::offline(s)
                && ["C1", "C2"].iter().all(|c| {
                    s.state()
                        .windows
                        .get(&cid(c))
                        .is_some_and(|w| w.messages().len() == 1)
                })
        })
    });
    let panes: Panes = view.read_with(cxv, |v, cx| {
        assert_eq!(v.split_contents(cx), ["C1", "C2"]);
        v.split_timelines(cx)
            .into_iter()
            .map(|t| t.unwrap().clone())
            .collect()
    });
    // Setup draws (images, the connection, the slide) must not count against
    // the first event a test pushes.
    let mut last = renders(&panes, cxv);
    loop {
        settle(cxv);
        let now = renders(&panes, cxv);
        if now == last {
            break;
        }
        last = now;
    }
    (e, panes, cxv)
}

fn message(c: &str, ts: &str, text: &str) -> Message {
    Message::new(mid(c, ts), Some(uid("u2")), Arc::from(text))
}

fn renders(panes: &Panes, cx: &mut VisualTestContext) -> Vec<usize> {
    panes
        .iter()
        .map(|t| t.read_with(cx, |t, _| t.renders()))
        .collect()
}

/// Pushes `ev` and returns how many times each pane's timeline drew.
fn drawn_by(e: &Env, panes: &Panes, cx: &mut VisualTestContext, ev: ProviderEvent) -> Vec<usize> {
    let before = renders(panes, cx);
    e.providers[0].push_event(ev);
    settle(cx);
    renders(panes, cx)
        .iter()
        .zip(before)
        .map(|(now, then)| now - then)
        .collect()
}

#[gpui::test]
async fn a_message_in_one_pane_does_not_draw_the_other(cx: &mut TestAppContext) {
    let (e, panes, cx) = start(cx);
    // The unfocused pane (C1), then the focused one (C2).
    for (c, shown, other) in [("C1", 0, 1), ("C2", 1, 0)] {
        let ev = ProviderEvent::MessagePosted(message(c, "2.000000", "hello"));
        let drawn = drawn_by(&e, &panes, cx, ev);
        assert!(
            drawn[shown] > 0,
            "{c}: its pane draws the message: {drawn:?}"
        );
        assert_eq!(drawn[other], 0, "{c}: the other pane: {drawn:?}");
    }
}

#[gpui::test]
async fn an_edit_or_a_reaction_in_one_pane_does_not_draw_the_other(cx: &mut TestAppContext) {
    let (e, panes, cx) = start(cx);
    let edited = ProviderEvent::MessageEdited {
        id: mid("C1", "1.000000"),
        text: Arc::from("edited"),
        plain: Arc::from("edited"),
        edited: domain::MessageTs(Arc::from("3.000000")),
    };
    let reaction = ProviderEvent::ReactionChanged {
        id: mid("C1", "1.000000"),
        emoji: EmojiRef {
            shortcode: Arc::from("party"),
            unicode: None,
            skin_tone: None,
        },
        user: uid("u2"),
        added: true,
    };
    for ev in [edited, reaction] {
        let drawn = drawn_by(&e, &panes, cx, ev.clone());
        assert!(drawn[0] > 0, "{ev:?}: {drawn:?}");
        assert_eq!(drawn[1], 0, "{ev:?}: {drawn:?}");
    }
}
