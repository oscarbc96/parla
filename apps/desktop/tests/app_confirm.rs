//! A control of an app message that asks before it is pressed, and what a
//! refused press offers.

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{
    Block, Capabilities, Control, ControlConfirm, ControlKind, ControlRef, Message, ProviderError,
    ProviderEvent, RichText,
};
use gpui::{TestAppContext, VisualTestContext};
use parla::root_view::{Phase, RootView};
use parla::workspaces::WorkspacesHandle;

/// Every message is one "Drop" button.
struct Parsed(RichText);

impl domain::ContentParser for Parsed {
    fn parse(&self, _: &Message) -> RichText {
        self.0.clone()
    }
}

fn parser(confirm: Option<ControlConfirm>) -> Arc<dyn domain::ContentParser> {
    let button = Control {
        action: Some(Arc::new(ControlRef {
            action_id: "drop".into(),
            block_id: "1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        confirm: confirm.map(Arc::new),
        ..Control::inert("Drop", ControlKind::Button)
    };
    Arc::new(Parsed(RichText {
        blocks: Arc::from(vec![Block::Actions(vec![button])]),
    }))
}

fn start(
    cx: &mut TestAppContext,
    confirm: Option<ControlConfirm>,
) -> (Env, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            interactive_controls: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(msg("C1", "1.000000", "x"));
    let e = env_with_parser(cx, "{}", vec![p], Some(parser(confirm)));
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
    let (view, cx) = cx.add_window_view(|window, cx| {
        let w = cx.global::<WorkspacesHandle>().0.clone();
        RootView::with_workspaces(&e.registry, w, window, cx)
    });
    settle(cx);
    view.read_with(cx, |v, _| assert_eq!(*v.phase(), Phase::Ready));
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    e.providers[0].push_event(ProviderEvent::Connected { reconnect: false });
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle(cx);
    (e, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, sel: &'static str) {
    draw(cx);
    let b = cx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    settle(cx);
}

fn presses(e: &Env) -> usize {
    e.providers[0]
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::PressControl { .. }))
        .count()
}

fn question() -> ControlConfirm {
    ControlConfirm {
        title: "Drop it?".into(),
        text: "This cannot be undone.".into(),
        ok: Some("Drop".into()),
        dismiss: Some("Keep".into()),
    }
}

#[gpui::test]
fn a_button_with_a_confirmation_asks_before_it_sends(cx: &mut TestAppContext) {
    let (e, cx) = start(cx, Some(question()));
    click(cx, "app-control-0");
    assert_eq!(presses(&e), 0, "nothing is sent before the answer");
    click(cx, "confirm-ok");
    assert_eq!(presses(&e), 1);
}

#[gpui::test]
fn declining_the_confirmation_sends_nothing(cx: &mut TestAppContext) {
    let (e, cx) = start(cx, Some(question()));
    click(cx, "app-control-0");
    click(cx, "confirm-cancel");
    draw(cx);
    assert!(cx.debug_bounds("confirm-ok").is_none(), "the dialog closed");
    assert_eq!(presses(&e), 0);
}

#[gpui::test]
fn a_refused_press_offers_the_official_client(cx: &mut TestAppContext) {
    let (e, cx) = start(cx, None);
    e.providers[0].fail_next(Op::PressControl, ProviderError::NotAllowed("no".into()));
    click(cx, "app-control-0");
    click(cx, "toast-action-0");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/C1/p1.000000")
    );
}
