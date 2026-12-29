//! Forwarding: the Forward action opens the dialog, confirming sends the
//! message to the chosen conversation with the note, Escape forwards nothing.

use std::sync::Arc;

use crate::support::*;
use components::{MessageAction, Timeline};
use domain::test_support::{Call, FakeProvider, cid, conv, member, mid, uid};
use domain::{Capabilities, ConversationKind, Message};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::root_view::{Phase, RootView};
use parla::session::WorkspaceSession;
use parla::workspaces::WorkspacesHandle;

fn mine() -> domain::MessageId {
    mid("D1", "2.000000")
}

struct Rig {
    env: Env,
    view: Entity<RootView>,
}

fn start(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            forward: true,
            ..Default::default()
        }),
    );
    let mut dm = conv("D1", "dm");
    dm.kind = ConversationKind::Direct;
    p.add_conversation(dm);
    p.add_conversation(conv("C2", "design"));
    p.add_member(member("u1", "Me"));
    p.add_message(Message::new(mine(), Some(uid("u1")), Arc::from("hello")));
    let e = env_with_parser(cx, "{}", vec![p], None);
    let dir = e.dir.path().to_path_buf();
    let w = workspaces(cx, &e);
    cx.update(|cx| {
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        cx.set_global(parla::removal::AppDirs {
            data: dir.join("data"),
            cache: dir.join("cache"),
        });
        cx.set_global(WorkspacesHandle(w.clone()));
    });
    let (view, cxv) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cxv);
    view.read_with(cxv, |v, _| assert_eq!(*v.phase(), Phase::Ready));
    let session = view.read_with(cxv, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(domain::ProviderEvent::Connected { reconnect: false });
    session.update(cxv, |s, cx| s.open(cid("D1"), cx));
    settle_until(cxv, |cx| {
        session.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&cid("D1"))
                .is_some_and(|w| w.messages().iter().any(|m| m.id == mine()))
        })
    });
    settle(cxv);
    (Rig { env: e, view }, cxv)
}

fn forwards(r: &Rig) -> Vec<(domain::ConversationId, String)> {
    r.env.providers[0]
        .calls()
        .iter()
        .filter_map(|c| match c {
            Call::Forward { to, note, .. } => Some((to.clone(), note.to_string())),
            _ => None,
        })
        .collect()
}

fn ask(r: &Rig, cx: &mut VisualTestContext) {
    let tl: Entity<Timeline<WorkspaceSession>> = r
        .view
        .read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    tl.update_in(cx, |t, window, cx| {
        t.run_action(MessageAction::Forward, mine(), window, cx)
    });
    settle(cx);
}

#[gpui::test]
async fn confirming_forwards_to_the_chosen_conversation(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    ask(&r, cx);
    let d = r
        .view
        .read_with(cx, |v, _| v.forward_dialog().cloned())
        .expect("the dialog opens");
    assert!(forwards(&r).is_empty(), "nothing is sent before the answer");
    d.update(cx, |d, cx| {
        let ix = d
            .shown()
            .iter()
            .position(|i| i.label.as_ref() == "design")
            .expect("design is listed");
        d.choose(ix, cx);
        d.set_note("fyi", cx);
        d.submit(cx);
    });
    settle(cx);
    assert_eq!(forwards(&r), vec![(cid("C2"), "fyi".to_string())]);
    assert!(r.view.read_with(cx, |v, _| v.forward_dialog().is_none()));
}

#[gpui::test]
async fn cancelling_forwards_nothing(cx: &mut TestAppContext) {
    let (r, cx) = start(cx);
    ask(&r, cx);
    assert!(r.view.read_with(cx, |v, _| v.forward_dialog().is_some()));
    cx.simulate_keystrokes("escape");
    settle(cx);
    assert!(r.view.read_with(cx, |v, _| v.forward_dialog().is_none()));
    assert!(forwards(&r).is_empty());
}
