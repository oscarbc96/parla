//! The catch-up view draws what it is given and turns its buttons into
//! events: Mark read drops the card, Mark all read drops every card, the
//! error card offers AI settings and Retry, and Escape closes the view.

use crate::common::{Mode, assert_hello};
use std::cell::RefCell;
use std::rc::Rc;

use components::ai_problem::AiProblem;
use components::catch_up::{
    CatchUpChannel, CatchUpData, CatchUpEvent, CatchUpStatus, CatchUpView, SummaryState,
};
use domain::test_support::{cid, ts};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

fn data(status: CatchUpStatus) -> CatchUpData {
    let ch = |id: &str, name: &str| CatchUpChannel {
        conversation: cid(id),
        label: name.to_string().into(),
        kind: domain::ConversationKind::Channel,
        messages: 2,
        mentions: 0,
        latest: Some(ts("1700000200.000000")),
        state: SummaryState::Done,
        bullets: vec!["one".into(), "two".into()],
    };
    let mut d = CatchUpData::new("Acme");
    d.model = Some("llama3.1".into());
    d.channels = vec![ch("C1", "general"), ch("C2", "random")];
    d.status = status;
    d
}

type Events = Rc<RefCell<Vec<CatchUpEvent>>>;

fn open(
    cx: &mut TestAppContext,
    status: CatchUpStatus,
) -> (Entity<CatchUpView>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, vcx) = cx.add_window_view(move |_, cx| CatchUpView::new(data(status), cx));
    let events: Events = Rc::default();
    let sink = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &CatchUpEvent, _| {
            sink.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    vcx.run_until_parked();
    (view, events, vcx)
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
async fn bullets_are_drawn_and_mark_read_drops_the_card(cx: &mut TestAppContext) {
    let (view, events, vcx) = open(cx, CatchUpStatus::Ready);
    assert!(vcx.debug_bounds("catch-up-bullet-1-1").is_some());
    assert!(vcx.debug_bounds("catch-up-model").is_some());
    click(vcx, "catch-up-mark-1");
    assert_eq!(
        events.borrow().as_slice(),
        [CatchUpEvent::MarkRead {
            conversation: cid("C2"),
            latest: ts("1700000200.000000"),
        }]
    );
    assert_eq!(view.read_with(vcx, |v, _| v.data().channels.len()), 1);
    click(vcx, "catch-up-mark-all");
    assert!(matches!(&events.borrow()[1], CatchUpEvent::MarkAllRead(all) if all.len() == 1));
    assert!(vcx.debug_bounds("catch-up-empty").is_some());
}

#[gpui::test]
async fn open_channel_and_escape(cx: &mut TestAppContext) {
    let (view, events, vcx) = open(cx, CatchUpStatus::Ready);
    click(vcx, "catch-up-open-0");
    assert_eq!(events.borrow()[0], CatchUpEvent::OpenChannel(cid("C1")));
    vcx.update(|window, cx| {
        let f = gpui::Focusable::focus_handle(view.read(cx), cx);
        window.focus(&f, cx);
    });
    vcx.simulate_keystrokes("escape");
    assert_eq!(events.borrow().last(), Some(&CatchUpEvent::Close));
}

#[gpui::test]
async fn the_error_card_offers_settings_and_retry(cx: &mut TestAppContext) {
    let (_view, events, vcx) = open(
        cx,
        CatchUpStatus::Problem(AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        }),
    );
    click(vcx, "catch-up-retry");
    click(vcx, "catch-up-settings");
    assert_eq!(
        events.borrow().as_slice(),
        [CatchUpEvent::Regenerate, CatchUpEvent::OpenSettings]
    );
}

#[gpui::test]
async fn ai_off_offers_settings_only(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = open(cx, CatchUpStatus::Problem(AiProblem::Off));
    assert!(vcx.debug_bounds("catch-up-off").is_some());
    assert!(vcx.debug_bounds("catch-up-settings").is_some());
    assert!(vcx.debug_bounds("catch-up-retry").is_none());
}

fn caught_up_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, cx| {
        let mut d = data(CatchUpStatus::Ready);
        d.channels.clear();
        CatchUpView::new(d, cx)
    });
    assert_hello(vcx, "catch-up-empty", mode);
}

fn caught_up_all_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, cx| {
        components::catch_up_all::CatchUpAllView::new(
            components::catch_up_all::CatchUpAllData::new(
                components::catch_up_all::CatchUpPeriod::Day,
            ),
            cx,
        )
    });
    assert_hello(vcx, "catch-up-all-empty", mode);
}

#[gpui::test]
fn catch_up_says_you_are_caught_up(cx: &mut TestAppContext) {
    caught_up_hello(cx, Mode::Live);
}

#[gpui::test]
fn catch_up_says_you_are_caught_up_reduced(cx: &mut TestAppContext) {
    caught_up_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn catch_up_says_you_are_caught_up_frozen(cx: &mut TestAppContext) {
    caught_up_hello(cx, Mode::Frozen);
}

#[gpui::test]
fn catch_up_all_says_you_are_caught_up(cx: &mut TestAppContext) {
    caught_up_all_hello(cx, Mode::Live);
}

#[gpui::test]
fn catch_up_all_says_you_are_caught_up_reduced(cx: &mut TestAppContext) {
    caught_up_all_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn catch_up_all_says_you_are_caught_up_frozen(cx: &mut TestAppContext) {
    caught_up_all_hello(cx, Mode::Frozen);
}
