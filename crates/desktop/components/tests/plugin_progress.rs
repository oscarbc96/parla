//! The plugin panel's progress row: the step a plugin reports, the slow
//! state with Cancel, a clicked button busy until the call finished, and the
//! error with Retry.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client_plugin_view::{ButtonBlock, ButtonLook, Node, NodeKind, ViewEvent, ViewTree};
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
fn a_new_step_restarts_the_slow_timer_and_clearing_cancels_it(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_progress(Some("One".into()), cx));
    vcx.executor()
        .advance_clock(SLOW_AFTER - Duration::from_secs(1));
    vcx.run_until_parked();
    view.update(vcx, |p, cx| p.set_progress(Some("Two".into()), cx));
    vcx.executor()
        .advance_clock(SLOW_AFTER - Duration::from_secs(1));
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |p, _| p.is_slow()));
    view.update(vcx, |p, cx| p.set_progress(None, cx));
    vcx.executor().advance_clock(SLOW_AFTER * 2);
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |p, _| p.is_slow()));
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
    // Nothing was sent yet: Retry re-sends a refresh.
    view.update(vcx, |p, cx| p.finish_event(Err("boom".into()), cx));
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
