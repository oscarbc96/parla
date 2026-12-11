//! The plugin panel's progress row: the step a plugin reports, the slow
//! state with Cancel, a clicked button busy until the call finished, and the
//! error with Retry.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client_plugin_view::{
    ButtonBlock, ButtonLook, FieldValue, Node, NodeKind, ViewEvent, ViewTree,
};
use components::PluginPanel;
use components::plugin_panel::{PluginPanelEvent, SLOW_AFTER};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

type Events = Rc<RefCell<Vec<PluginPanelEvent>>>;

fn panel(cx: &mut TestAppContext) -> (Entity<PluginPanel>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, vcx) = cx
        .add_window_view(|_, cx| PluginPanel::new("p:1".into(), "GitHub".into(), "PR".into(), cx));
    let events = Events::default();
    let seen = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &PluginPanelEvent, _| {
            seen.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    vcx.run_until_parked();
    (view, events, vcx)
}

fn tree() -> Arc<ViewTree> {
    Arc::new(ViewTree {
        nodes: vec![
            Node {
                id: None,
                parent: None,
                kind: NodeKind::Column,
            },
            Node {
                id: Some("approve".into()),
                parent: Some(0),
                kind: NodeKind::Button(ButtonBlock {
                    label: "Approve".into(),
                    look: ButtonLook::Default,
                    disabled: false,
                }),
            },
        ],
        header: None,
    })
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn step(view: &Entity<PluginPanel>, vcx: &mut VisualTestContext) -> Option<String> {
    view.read_with(vcx, |p, _| p.progress().map(|s| s.to_string()))
}

#[gpui::test]
fn the_step_shows_and_clears_and_a_new_step_replaces_it(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    assert!(vcx.debug_bounds("plugin-panel-progress").is_none());
    for text in ["Starting GitHub plugin…", "Loading pull request #385…"] {
        view.update(vcx, |p, cx| p.set_progress(Some(text.into()), cx));
        vcx.run_until_parked();
        assert_eq!(step(&view, vcx).as_deref(), Some(text));
        assert!(vcx.debug_bounds("plugin-panel-progress").is_some());
        // Before the first tree the row sits above the skeleton.
        assert!(vcx.debug_bounds("plugin-panel-loading").is_some());
    }
    view.update(vcx, |p, cx| p.set_progress(None, cx));
    vcx.run_until_parked();
    assert_eq!(step(&view, vcx), None);
    assert!(vcx.debug_bounds("plugin-panel-progress").is_none());
}

#[gpui::test]
fn the_content_stays_while_the_row_shows_over_a_tree(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    view.update(vcx, |p, cx| p.set_progress(Some("Updating…".into()), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-panel-progress").is_some());
    assert!(vcx.debug_bounds("pv-approve").is_some());
    assert!(vcx.debug_bounds("plugin-panel-loading").is_none());
}

#[gpui::test]
fn the_slow_message_and_cancel_wait_for_the_threshold(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("Loading…".into()), cx));
    vcx.run_until_parked();
    vcx.executor()
        .advance_clock(SLOW_AFTER - Duration::from_millis(1));
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |p, _| p.is_slow()));
    assert!(vcx.debug_bounds("plugin-panel-cancel").is_none());
    vcx.executor().advance_clock(Duration::from_millis(2));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |p, _| p.is_slow()));
    click(vcx, "plugin-panel-cancel");
    assert_eq!(*events.borrow(), [PluginPanelEvent::Cancel]);
    // Cancel clears the row at once.
    assert_eq!(step(&view, vcx), None);
    assert!(vcx.debug_bounds("plugin-panel-cancel").is_none());
}

#[gpui::test]
fn a_step_change_keeps_the_slow_timer_running_and_clearing_resets_it(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("One".into()), cx));
    vcx.executor().advance_clock(Duration::from_secs(3));
    vcx.run_until_parked();
    view.update(vcx, |p, cx| p.set_progress(Some("Two".into()), cx));
    vcx.executor()
        .advance_clock(SLOW_AFTER - Duration::from_secs(3) + Duration::from_millis(1));
    vcx.run_until_parked();
    assert!(
        view.read_with(vcx, |p, _| p.is_slow()),
        "slow shows 5 s after the first step"
    );
    view.update(vcx, |p, cx| p.set_progress(None, cx));
    assert!(!view.read_with(vcx, |p, _| p.is_slow()));
    view.update(vcx, |p, cx| p.set_progress(Some("Three".into()), cx));
    vcx.executor()
        .advance_clock(SLOW_AFTER - Duration::from_millis(1));
    vcx.run_until_parked();
    assert!(
        !view.read_with(vcx, |p, _| p.is_slow()),
        "a new run restarts"
    );
}

#[gpui::test]
fn a_clicked_button_is_busy_until_the_call_finished(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    vcx.run_until_parked();
    click(vcx, "pv-approve");
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Click("approve".into()))]
    );
    assert_eq!(
        view.read_with(vcx, |p, _| p.pending()),
        Some("approve".to_string())
    );
    // Busy means disabled: a second click sends nothing.
    click(vcx, "pv-approve");
    assert_eq!(events.borrow().len(), 1);
    view.update(vcx, |p, cx| p.finish_event(Ok(()), cx));
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |p, _| p.pending()), None);
    click(vcx, "pv-approve");
    assert_eq!(events.borrow().len(), 2);
}

#[gpui::test]
fn an_error_shows_retry_which_sends_the_same_event_again(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    vcx.run_until_parked();
    click(vcx, "pv-approve");
    view.update(vcx, |p, cx| p.finish_event(Err("boom".into()), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-panel-error").is_some());
    click(vcx, "plugin-panel-retry");
    assert_eq!(
        *events.borrow(),
        [
            PluginPanelEvent::View(ViewEvent::Click("approve".into())),
            PluginPanelEvent::View(ViewEvent::Click("approve".into())),
        ]
    );
    // The error went away and the button is busy again.
    assert!(vcx.debug_bounds("plugin-panel-error").is_none());
    assert_eq!(
        view.read_with(vcx, |p, _| p.pending()),
        Some("approve".to_string())
    );
}

#[gpui::test]
fn a_failure_before_any_tree_replaces_the_skeleton_with_retry(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("Loading…".into()), cx));
    // Nothing was sent yet: Retry re-sends a refresh. The host clears the
    // step when the call returns.
    view.update(vcx, |p, cx| p.finish_event(Err("boom".into()), cx));
    view.update(vcx, |p, cx| p.set_progress(None, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-panel-error").is_some());
    assert!(vcx.debug_bounds("plugin-panel-loading").is_none());
    assert_eq!(step(&view, vcx), None);
    click(vcx, "plugin-panel-retry");
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Refresh)]
    );
}

fn change(text: &str) -> ViewEvent {
    ViewEvent::Change {
        node: "field".into(),
        value: FieldValue::Text(text.into()),
    }
}

fn send(view: &Entity<PluginPanel>, vcx: &mut VisualTestContext, ev: ViewEvent) -> Option<u64> {
    view.update(vcx, |p, cx| {
        p.send_event(ev, cx);
        p.event_ticket()
    })
}

fn finish(
    view: &Entity<PluginPanel>,
    vcx: &mut VisualTestContext,
    ticket: Option<u64>,
    result: Result<(), String>,
) {
    view.update(vcx, |p, cx| p.finish_event_for(ticket, result, cx));
    vcx.run_until_parked();
}

#[gpui::test]
fn typing_while_a_click_is_in_flight_keeps_the_button_busy(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    let click_ticket = send(&view, vcx, ViewEvent::Click("approve".into()));
    let typing = send(&view, vcx, change("a"));
    assert_eq!(typing, None, "a keystroke is not a tracked action");
    assert_eq!(
        view.read_with(vcx, |p, _| p.pending()),
        Some("approve".to_string())
    );
    finish(&view, vcx, typing, Ok(()));
    assert_eq!(
        view.read_with(vcx, |p, _| p.pending()),
        Some("approve".to_string())
    );
    finish(&view, vcx, click_ticket, Ok(()));
    assert_eq!(view.read_with(vcx, |p, _| p.pending()), None);
}

#[gpui::test]
fn a_later_change_finishing_does_not_hide_retry_and_retry_resends_the_click(
    cx: &mut TestAppContext,
) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    let click_ticket = send(&view, vcx, ViewEvent::Click("approve".into()));
    finish(&view, vcx, click_ticket, Err("boom".into()));
    assert!(view.read_with(vcx, |p, _| p.has_failed()));
    let typing = send(&view, vcx, change("a"));
    assert!(
        view.read_with(vcx, |p, _| p.has_failed()),
        "typing keeps the error"
    );
    finish(&view, vcx, typing, Ok(()));
    assert!(view.read_with(vcx, |p, _| p.has_failed()));
    click(vcx, "plugin-panel-retry");
    assert_eq!(
        events.borrow().last(),
        Some(&PluginPanelEvent::View(ViewEvent::Click("approve".into())))
    );
}

#[gpui::test]
fn an_older_click_finishing_does_not_release_the_newer_one(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    let a = send(&view, vcx, ViewEvent::Click("approve".into()));
    let b = send(&view, vcx, ViewEvent::Click("approve".into()));
    assert_ne!(a, b);
    finish(&view, vcx, a, Err("late".into()));
    assert_eq!(
        view.read_with(vcx, |p, _| p.pending()),
        Some("approve".to_string())
    );
    assert!(!view.read_with(vcx, |p, _| p.has_failed()));
    finish(&view, vcx, b, Ok(()));
    assert_eq!(view.read_with(vcx, |p, _| p.pending()), None);
}

#[gpui::test]
fn a_stale_done_keeps_the_progress_row_and_its_slow_timer(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    let a = send(&view, vcx, ViewEvent::Click("approve".into()));
    let _b = send(&view, vcx, ViewEvent::Click("approve".into()));
    view.update(vcx, |p, cx| p.set_progress(Some("B step".into()), cx));
    finish(&view, vcx, a, Ok(()));
    assert_eq!(step(&view, vcx).as_deref(), Some("B step"));
    vcx.executor()
        .advance_clock(SLOW_AFTER + Duration::from_millis(1));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |p, _| p.is_slow()));
}

#[gpui::test]
fn finishing_a_call_leaves_the_step_to_the_host(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("Loading…".into()), cx));
    view.update(vcx, |p, cx| p.finish_event(Ok(()), cx));
    assert_eq!(step(&view, vcx).as_deref(), Some("Loading…"));
}

#[gpui::test]
fn a_busy_button_keeps_its_size(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    vcx.run_until_parked();
    let before = vcx.debug_bounds("pv-approve").expect("drawn");
    click(vcx, "pv-approve");
    let busy = vcx.debug_bounds("pv-approve").expect("drawn");
    assert_eq!(
        busy.size, before.size,
        "the spinner does not move the label"
    );
    view.update(vcx, |p, cx| p.finish_event(Ok(()), cx));
    vcx.run_until_parked();
    assert_eq!(
        vcx.debug_bounds("pv-approve").expect("drawn").size,
        before.size
    );
}

#[gpui::test]
fn the_failure_text_names_the_error_and_falls_back_without_one(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    view.update(vcx, |p, cx| {
        p.finish_event(Err("  rate limited  ".into()), cx)
    });
    assert_eq!(
        view.read_with(vcx, |p, _| p.failed_text().map(|s| s.to_string())),
        Some("GitHub could not finish: rate limited".to_string())
    );
    view.update(vcx, |p, cx| p.finish_event(Err(String::new()), cx));
    assert_eq!(
        view.read_with(vcx, |p, _| p.failed_text().map(|s| s.to_string())),
        Some("GitHub could not finish that.".to_string())
    );
    let long = "x".repeat(500);
    view.update(vcx, |p, cx| p.finish_event(Err(long), cx));
    let text = view
        .read_with(vcx, |p, _| p.failed_text().map(|s| s.to_string()))
        .expect("failed");
    assert!(text.chars().count() < 260, "{}", text.chars().count());
}

fn past_spinner_delay(vcx: &mut VisualTestContext) {
    vcx.executor()
        .advance_clock(themes::metrics::DURATION_SPINNER_DELAY + Duration::from_millis(1));
    vcx.run_until_parked();
}

#[gpui::test]
fn the_progress_row_spins_only_after_the_delay(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("Loading…".into()), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-panel-progress").is_some());
    assert!(vcx.debug_bounds("spinner").is_some(), "the box is reserved");
    assert!(
        vcx.debug_bounds("spinner-glyph").is_none(),
        "not before the delay"
    );
    past_spinner_delay(vcx);
    assert!(
        vcx.debug_bounds("spinner-glyph").is_some(),
        "after the delay"
    );
}

#[gpui::test]
fn a_busy_button_spins_after_the_delay_and_keeps_its_bounds(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tree(), cx));
    vcx.run_until_parked();
    let before = vcx.debug_bounds("pv-approve").expect("drawn");
    click(vcx, "pv-approve");
    assert!(
        vcx.debug_bounds("spinner-glyph").is_none(),
        "not before the delay"
    );
    past_spinner_delay(vcx);
    assert!(
        vcx.debug_bounds("spinner-glyph").is_some(),
        "after the delay"
    );
    assert_eq!(vcx.debug_bounds("pv-approve").expect("drawn"), before);
}
