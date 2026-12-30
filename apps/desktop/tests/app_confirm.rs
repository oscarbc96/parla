//! A control of an app message that asks before it is pressed, and what a
//! refused press offers.

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, mid, msg, uid};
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

const LINK: &str = "https://example.test/report";

/// Every message is one "Open" link button.
fn link_parser(confirm: Option<ControlConfirm>) -> Arc<dyn domain::ContentParser> {
    let button = Control {
        url: Some(LINK.into()),
        confirm: confirm.map(Arc::new),
        ..Control::inert("Open", ControlKind::Button)
    };
    Arc::new(Parsed(RichText {
        blocks: Arc::from(vec![Block::Actions(vec![button])]),
    }))
}

/// Every message is one "Open" link button the app also hears about.
fn app_link_parser(confirm: Option<ControlConfirm>) -> Arc<dyn domain::ContentParser> {
    let button = Control {
        url: Some(LINK.into()),
        action: Some(Arc::new(ControlRef {
            action_id: "open".into(),
            block_id: "1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        confirm: confirm.map(Arc::new),
        ..Control::inert("Open", ControlKind::Button)
    };
    Arc::new(Parsed(RichText {
        blocks: Arc::from(vec![Block::Actions(vec![button])]),
    }))
}

fn start(
    cx: &mut TestAppContext,
    confirm: Option<ControlConfirm>,
) -> (Env, &mut VisualTestContext) {
    start_with(cx, parser(confirm))
}

fn start_with(
    cx: &mut TestAppContext,
    parser: Arc<dyn domain::ContentParser>,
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
    let e = env_with_parser(cx, "{}", vec![p], Some(parser));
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
        danger: false,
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

#[gpui::test]
fn a_link_button_with_a_confirmation_asks_before_it_opens(cx: &mut TestAppContext) {
    let (_e, cx) = start_with(cx, link_parser(Some(question())));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url(), None, "nothing opens before the answer");
    click(cx, "confirm-ok");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
}

#[gpui::test]
fn declining_the_question_of_a_link_button_opens_nothing(cx: &mut TestAppContext) {
    let (_e, cx) = start_with(cx, link_parser(Some(question())));
    click(cx, "app-control-0");
    click(cx, "confirm-cancel");
    assert_eq!(cx.opened_url(), None);
}

#[gpui::test]
fn a_link_button_without_a_confirmation_opens_at_once(cx: &mut TestAppContext) {
    let (_e, cx) = start_with(cx, link_parser(None));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
}

#[gpui::test]
fn deleting_the_message_takes_its_question_with_it(cx: &mut TestAppContext) {
    let (e, cx) = start(cx, Some(question()));
    click(cx, "app-control-0");
    e.providers[0].push_event(ProviderEvent::MessageDeleted(mid("C1", "1.000000")));
    settle(cx);
    draw(cx);
    assert!(cx.debug_bounds("confirm-ok").is_none(), "the dialog closed");
    assert_eq!(presses(&e), 0);
}

#[gpui::test]
fn a_link_button_opens_and_sends_the_press(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(None));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    assert_eq!(presses(&e), 1);
}

#[gpui::test]
fn a_refused_press_does_not_stop_the_opening(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(None));
    e.providers[0].fail_next(Op::PressControl, ProviderError::NotAllowed("no".into()));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    // The fake records no refused call; the refusal's toast shows it was sent.
    assert!(cx.debug_bounds("toast-action-0").is_some());
}

#[gpui::test]
fn a_link_button_asks_before_it_opens_and_sends(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(Some(question())));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url(), None, "nothing opens before the answer");
    assert_eq!(presses(&e), 0, "nothing is sent before the answer");
    click(cx, "confirm-ok");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    assert_eq!(presses(&e), 1);
}

#[gpui::test]
fn declining_the_question_of_an_app_link_button_does_neither(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(Some(question())));
    click(cx, "app-control-0");
    click(cx, "confirm-cancel");
    assert_eq!(cx.opened_url(), None);
    assert_eq!(presses(&e), 0);
}

fn right_click(cx: &mut VisualTestContext, sel: &'static str) {
    draw(cx);
    let at = cx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"))
        .center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    settle(cx);
    draw(cx);
}

/// The menu copies only: its "Open link" would skip the question and the press.
#[gpui::test]
fn the_menu_of_a_link_button_copies_its_address(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(Some(question())));
    right_click(cx, "app-control-0");
    assert!(cx.debug_bounds("message-link-copy").is_some(), "the menu");
    assert!(cx.debug_bounds("message-link-open").is_none());
    click(cx, "message-link-copy");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(LINK)
    );
    assert_eq!(cx.opened_url(), None);
    assert_eq!(presses(&e), 0);
}

/// Walks the tab stops until the focused control's accessible name is `name`.
fn focus_named(cx: &mut VisualTestContext, name: &str) {
    cx.simulate_accessibility_activation();
    for _ in 0..200 {
        cx.update(|w, cx| {
            w.focus_next(cx);
            w.refresh();
        });
        draw(cx);
        let json = cx
            .update(|w, _| w.debug_a11y_tree_json())
            .expect("accessibility is active");
        let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
        let label = tree["gpui_focus"]
            .as_str()
            .and_then(|id| tree["nodes"][id]["aria"]["label"].as_str());
        if label == Some(name) {
            return;
        }
    }
    panic!("no tab stop named {name}");
}

#[gpui::test]
fn shift_f10_opens_the_menu_of_a_link_button(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, app_link_parser(None));
    focus_named(cx, "Open");
    cx.simulate_keystrokes("shift-f10");
    settle(cx);
    draw(cx);
    assert!(cx.debug_bounds("message-link-copy").is_some(), "the menu");
    assert!(cx.debug_bounds("message-link-open").is_none());
    assert_eq!(cx.opened_url(), None);
    assert_eq!(presses(&e), 0);
}

/// Every message is a table whose second cell is a "Drop" button.
fn cell_parser(confirm: Option<ControlConfirm>) -> Arc<dyn domain::ContentParser> {
    let control = Control {
        action: Some(Arc::new(ControlRef {
            action_id: "drop".into(),
            block_id: "1".into(),
            payload: "{}".into(),
            container: "m".into(),
        })),
        url: Some(LINK.into()),
        confirm: confirm.map(Arc::new),
        ..Control::inert("Drop", ControlKind::Button)
    };
    let text = vec![domain::Inline::Text {
        text: "Report".into(),
        style: Default::default(),
    }];
    Arc::new(Parsed(RichText {
        blocks: Arc::from(vec![Block::Table {
            header: false,
            rows: vec![vec![text.clone(), text]],
            controls: vec![domain::CellControl {
                row: 0,
                cell: 1,
                control,
            }],
        }]),
    }))
}

#[gpui::test]
fn a_cell_button_asks_before_it_opens_and_sends(cx: &mut TestAppContext) {
    let (e, cx) = start_with(cx, cell_parser(Some(question())));
    click(cx, "app-control-0");
    assert_eq!(cx.opened_url(), None, "nothing opens before the answer");
    assert_eq!(presses(&e), 0, "nothing is sent before the answer");
    click(cx, "confirm-ok");
    assert_eq!(cx.opened_url().as_deref(), Some(LINK));
    assert_eq!(presses(&e), 1);
}
