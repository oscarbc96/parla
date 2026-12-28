//! The native workspace picker's state: which rows start ticked, what can be
//! ticked, and how each row's progress is tracked while workspaces are added.

use components::workspace_picker::{AddState, WorkspaceChoice, WorkspacePickerModel};

fn choice(
    id: &str,
    added: bool,
    signed_out: bool,
    sso: bool,
    two_factor: bool,
    needs_sign_in: bool,
) -> WorkspaceChoice {
    WorkspaceChoice {
        id: id.into(),
        name: format!("{id} Workspace"),
        domain: format!("{id}.example"),
        icon: None,
        sso,
        two_factor,
        signed_out,
        added,
        updated: false,
        updating: false,
        update_error: false,
        needs_sign_in,
    }
}

#[gpui::test]
fn cancel_mid_refresh_reports_the_keys_already_saved(cx: &mut gpui::TestAppContext) {
    use components::workspace_picker::{
        AddStep, RefreshOutcome, RefreshStep, WorkspaceAdder, WorkspacePicker, WorkspacePickerEvent,
    };
    use futures::channel::mpsc::UnboundedSender;

    use settings::WorkspaceKey;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Adder {
        held: Rc<RefCell<Option<UnboundedSender<RefreshStep>>>>,
    }
    impl WorkspaceAdder for Adder {
        fn refresh(
            &self,
            ids: Vec<String>,
            progress: UnboundedSender<RefreshStep>,
            _: &dyn components::sign_in::SignInHost,
        ) -> components::sign_in::HostTask<()> {
            let _ = progress.unbounded_send(RefreshStep {
                id: ids[0].clone(),
                outcome: RefreshOutcome::Updated(WorkspaceKey::new("test", &ids[0])),
            });
            // Hold the sender so the refresh stays in progress for the rest.
            *self.held.borrow_mut() = Some(progress);
            components::sign_in::host_ready(())
        }
        fn add(
            &self,
            _ids: Vec<String>,
            _progress: UnboundedSender<AddStep>,
            _: &dyn components::sign_in::SignInHost,
        ) -> components::sign_in::HostTask<
            Result<Vec<components::sign_in::Candidate>, components::sign_in::SignInError>,
        > {
            components::sign_in::host_ready(Ok(Vec::new()))
        }
    }

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });

    let held = Rc::new(RefCell::new(None));
    let adder = Rc::new(Adder { held: held.clone() });
    let rows = vec![
        WorkspaceChoice {
            id: "T1".into(),
            name: "T1 Workspace".into(),
            domain: "one".into(),
            icon: None,
            sso: false,
            two_factor: false,
            signed_out: false,
            added: true,
            updated: false,
            updating: true,
            update_error: false,
            needs_sign_in: false,
        },
        WorkspaceChoice {
            id: "T2".into(),
            name: "T2 Workspace".into(),
            domain: "two".into(),
            icon: None,
            sso: false,
            two_factor: false,
            signed_out: false,
            added: true,
            updated: false,
            updating: true,
            update_error: false,
            needs_sign_in: false,
        },
    ];
    let (view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            adder,
            Vec::new(),
            vec!["T1".into(), "T2".into()],
            cx,
        )
    });
    let events: Rc<RefCell<Vec<WorkspacePickerEvent>>> = Rc::default();
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &WorkspacePickerEvent, _| {
            sink.borrow_mut().push(e.clone());
        })
        .detach();
    });

    // Render once to start the refresh and process the first outcome.
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();

    cx.update(|_, cx| {
        view.update(cx, |picker, cx| picker.cancel(cx));
    });

    assert_eq!(
        *events.borrow(),
        vec![WorkspacePickerEvent::Added(vec![WorkspaceKey::new(
            "test", "T1"
        )])],
        "the key saved before cancel is reported"
    );
}

#[gpui::test]
fn escape_after_a_partial_add_closes_and_keeps_the_added_workspace(cx: &mut gpui::TestAppContext) {
    use components::sign_in::{Candidate, SignInError};
    use components::workspace_picker::{
        AddStep, WorkspaceAdder, WorkspacePicker, WorkspacePickerEvent,
    };
    use futures::channel::mpsc::UnboundedSender;

    use settings::WorkspaceKey;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct Partial;
    impl WorkspaceAdder for Partial {
        fn add(
            &self,
            _ids: Vec<String>,
            progress: UnboundedSender<AddStep>,
            _: &dyn components::sign_in::SignInHost,
        ) -> components::sign_in::HostTask<Result<Vec<Candidate>, SignInError>> {
            let _ = progress.unbounded_send(AddStep {
                id: "T1".into(),
                state: AddState::Done,
                saved: Some(WorkspaceKey::new("test", "T1")),
            });
            let _ = progress.unbounded_send(AddStep {
                id: "T2".into(),
                state: AddState::Failed,
                saved: None,
            });
            components::sign_in::host_ready(Ok(vec![Candidate {
                key: WorkspaceKey::new("test", "T1"),
                name: "T1 Workspace".into(),
                ready: true,
            }]))
        }
    }

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let rows = vec![
        choice("T1", false, false, false, false, false),
        choice("T2", false, false, false, false, false),
    ];
    let (view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            Rc::new(Partial),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    let events: Rc<RefCell<Vec<WorkspacePickerEvent>>> = Rc::default();
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &WorkspacePickerEvent, _| {
            sink.borrow_mut().push(e.clone());
        })
        .detach();
    });
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    view.update_in(cx, |p, window, cx| p.add(window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    assert!(
        cx.debug_bounds("workspace-picker-close").is_some(),
        "a partial add shows Close"
    );
    cx.simulate_keystrokes("escape");
    let events = events.borrow();
    assert!(
        matches!(events.as_slice(), [WorkspacePickerEvent::Added(keys)] if keys.len() == 1),
        "{events:?}"
    );
}

/// Keeps the senders of its refresh and its add, so a test reports each step
/// at the moment it wants.
#[derive(Default)]
struct HeldAdder {
    refresh: std::cell::RefCell<
        Option<futures::channel::mpsc::UnboundedSender<components::workspace_picker::RefreshStep>>,
    >,
    add: std::cell::RefCell<
        Option<futures::channel::mpsc::UnboundedSender<components::workspace_picker::AddStep>>,
    >,
}

impl HeldAdder {
    /// Reports that `id` was refreshed. `false` when nobody listens any more.
    fn refreshed(&self, id: &str) -> bool {
        use components::workspace_picker::{RefreshOutcome, RefreshStep};
        let step = RefreshStep {
            id: id.into(),
            outcome: RefreshOutcome::Updated(settings::WorkspaceKey::new("test", id)),
        };
        let progress = self.refresh.borrow();
        let progress = progress.as_ref().expect("the refresh runs");
        progress.unbounded_send(step).is_ok()
    }

    /// Reports that the add stored `id`. `false` when nobody listens any more.
    fn added(&self, id: &str) -> bool {
        let step = components::workspace_picker::AddStep {
            id: id.into(),
            state: AddState::Done,
            saved: Some(settings::WorkspaceKey::new("test", id)),
        };
        let progress = self.add.borrow();
        let progress = progress.as_ref().expect("the add runs");
        progress.unbounded_send(step).is_ok()
    }
}

impl components::workspace_picker::WorkspaceAdder for HeldAdder {
    fn refresh(
        &self,
        _ids: Vec<String>,
        progress: futures::channel::mpsc::UnboundedSender<
            components::workspace_picker::RefreshStep,
        >,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<()> {
        *self.refresh.borrow_mut() = Some(progress);
        Box::pin(std::future::pending())
    }

    fn add(
        &self,
        _ids: Vec<String>,
        progress: futures::channel::mpsc::UnboundedSender<components::workspace_picker::AddStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<
        Result<Vec<components::sign_in::Candidate>, components::sign_in::SignInError>,
    > {
        *self.add.borrow_mut() = Some(progress);
        Box::pin(std::future::pending())
    }
}

type PickerEvents =
    std::rc::Rc<std::cell::RefCell<Vec<components::workspace_picker::WorkspacePickerEvent>>>;

/// An open list with `rows` whose refresh of T1 runs, and what it reports.
fn open_held<'a>(
    adder: &std::rc::Rc<HeldAdder>,
    rows: Vec<WorkspaceChoice>,
    cx: &'a mut gpui::TestAppContext,
) -> (
    gpui::Entity<components::workspace_picker::WorkspacePicker>,
    PickerEvents,
    &'a mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let adder = adder.clone();
    let (view, cx) = cx.add_window_view(|_, cx| {
        components::workspace_picker::WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            adder,
            Vec::new(),
            vec!["T1".into()],
            cx,
        )
    });
    let events = PickerEvents::default();
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(
            &view,
            move |_, e: &components::workspace_picker::WorkspacePickerEvent, _| {
                sink.borrow_mut().push(e.clone());
            },
        )
        .detach();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    (view, events, cx)
}

/// PAR-421: a step the list has not looked at yet still counts, and none is
/// taken after the cancel, so the provider knows to undo its save.
#[gpui::test]
fn cancel_reports_a_refresh_still_in_the_queue_and_takes_no_more(cx: &mut gpui::TestAppContext) {
    let adder = std::rc::Rc::new(HeldAdder::default());
    let rows = vec![choice("T1", true, false, false, false, false)];
    let (view, events, cx) = open_held(&adder, rows, cx);
    let late = view.update(cx, |picker, cx| {
        assert!(adder.refreshed("T1"));
        picker.cancel(cx);
        adder.refreshed("T1")
    });
    assert_eq!(
        *events.borrow(),
        vec![components::workspace_picker::WorkspacePickerEvent::Added(
            vec![settings::WorkspaceKey::new("test", "T1")]
        )]
    );
    assert!(!late, "a step after the cancel is refused");
}

/// The same when the host ends the list without an event.
#[gpui::test]
fn what_is_saved_includes_a_refresh_still_in_the_queue(cx: &mut gpui::TestAppContext) {
    let adder = std::rc::Rc::new(HeldAdder::default());
    let rows = vec![choice("T1", true, false, false, false, false)];
    let (view, _events, cx) = open_held(&adder, rows, cx);
    let (saved, late) = view.update(cx, |picker, _| {
        assert!(adder.refreshed("T1"));
        (picker.saved(), adder.refreshed("T1"))
    });
    assert_eq!(saved, vec![settings::WorkspaceKey::new("test", "T1")]);
    assert!(!late, "a step after the end is refused");
}

/// A workspace already in Parla that needs the user goes through the add: its
/// new sign-in is reported too when the list is cancelled before the add ends.
#[gpui::test]
fn cancel_reports_a_workspace_the_add_signed_in_again(cx: &mut gpui::TestAppContext) {
    let adder = std::rc::Rc::new(HeldAdder::default());
    let rows = vec![
        choice("T1", true, false, false, false, true),
        choice("T2", false, false, false, false, false),
    ];
    let (view, events, cx) = open_held(&adder, rows, cx);
    view.update_in(cx, |picker, window, cx| {
        picker.choose("T1", cx);
        picker.add(window, cx);
    });
    cx.run_until_parked();
    assert!(adder.added("T1"));
    cx.run_until_parked();
    let late = view.update(cx, |picker, cx| {
        picker.cancel(cx);
        adder.added("T1")
    });
    assert_eq!(
        *events.borrow(),
        vec![components::workspace_picker::WorkspacePickerEvent::Added(
            vec![settings::WorkspaceKey::new("test", "T1")]
        )]
    );
    assert!(!late, "a step after the cancel is refused");
}

/// A picker whose rows never get added: the footer is all these tests need.
struct NoAdd;

impl components::workspace_picker::WorkspaceAdder for NoAdd {
    fn add(
        &self,
        _ids: Vec<String>,
        _progress: futures::channel::mpsc::UnboundedSender<components::workspace_picker::AddStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<
        Result<Vec<components::sign_in::Candidate>, components::sign_in::SignInError>,
    > {
        components::sign_in::host_ready(Ok(Vec::new()))
    }
}

/// Draws a picker with `rows` and clicks `selector`, returning what it
/// reported: the footer's way out, or the row's own click.
fn click_in_picker(
    rows: Vec<WorkspaceChoice>,
    selector: &'static str,
    cx: &mut gpui::TestAppContext,
) -> Vec<components::workspace_picker::WorkspacePickerEvent> {
    use components::workspace_picker::{WorkspacePicker, WorkspacePickerEvent};
    use std::cell::RefCell;
    use std::rc::Rc;

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            Rc::new(NoAdd),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    let events: Rc<RefCell<Vec<WorkspacePickerEvent>>> = Rc::default();
    let sink = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &WorkspacePickerEvent, _| {
            sink.borrow_mut().push(e.clone());
        })
        .detach();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} painted"))
        .center();
    cx.simulate_click(at, gpui::Modifiers::none());
    events.borrow().clone()
}

#[gpui::test]
fn back_leaves_the_workspace_list(cx: &mut gpui::TestAppContext) {
    let events = click_in_picker(
        vec![choice("T1", false, false, false, false, false)],
        "workspace-picker-back",
        cx,
    );
    assert_eq!(
        events,
        vec![components::workspace_picker::WorkspacePickerEvent::Cancelled]
    );
}

#[gpui::test]
fn use_another_account_leaves_the_workspace_list(cx: &mut gpui::TestAppContext) {
    let events = click_in_picker(
        vec![choice("T1", false, false, false, false, false)],
        "workspace-picker-another-account",
        cx,
    );
    assert_eq!(
        events,
        vec![components::workspace_picker::WorkspacePickerEvent::Cancelled]
    );
}

#[gpui::test]
fn an_added_workspace_carries_the_already_added_chip(cx: &mut gpui::TestAppContext) {
    use components::workspace_picker::WorkspacePicker;
    use std::rc::Rc;

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let rows = vec![
        choice("T1", true, false, false, false, false),
        choice("T2", false, false, false, false, false),
    ];
    let (_view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            Rc::new(NoAdd),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("workspace-picker-added-chip").is_some(),
        "the added workspace shows its chip"
    );
}

#[gpui::test]
fn a_very_long_workspace_name_stays_on_one_line_in_its_row(cx: &mut gpui::TestAppContext) {
    use components::workspace_picker::WorkspacePicker;
    use std::rc::Rc;

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut long = choice("T1", false, false, false, false, false);
    long.name = "A workspace with a very long display name ".repeat(8);
    let (_view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(vec![long]),
            Rc::new(NoAdd),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let row = cx
        .debug_bounds("workspace-picker-row-T1")
        .expect("the row is drawn");
    let name = cx
        .debug_bounds("workspace-picker-name-T1")
        .expect("the name is drawn");
    assert!(name.right() <= row.right(), "the name runs past its row");
    assert!(
        name.size.height < gpui::px(30.0),
        "the name wraps to {:?}, more than one line",
        name.size.height
    );
}

/// PAR-219: at any width and in every language the footer is one row, or the
/// primary button alone on top at full width with the rest on one row below.
#[gpui::test]
fn the_footer_is_one_row_or_a_deliberate_stack(cx: &mut gpui::TestAppContext) {
    use components::workspace_picker::WorkspacePicker;
    use std::rc::Rc;

    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let rows = vec![choice("T1", false, false, false, false, false)];
    let (view, cx) = cx.add_window_view(|_, cx| {
        WorkspacePicker::new(
            WorkspacePickerModel::new(rows),
            Rc::new(NoAdd),
            Vec::new(),
            Vec::new(),
            cx,
        )
    });
    let widths = [
        themes::metrics::LAYOUT_SIGN_IN_MIN_WIDTH,
        themes::metrics::LAYOUT_SIGN_IN_WIDTH,
    ];
    for code in ["en", "es", "ca"] {
        cx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code(code.parse().unwrap())));
        for width in widths {
            cx.simulate_resize(gpui::size(width, themes::metrics::LAYOUT_SIGN_IN_HEIGHT));
            view.update(cx, |_, cx| cx.notify());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let mut bounds = |id: &'static str| {
                cx.debug_bounds(id)
                    .unwrap_or_else(|| panic!("{id} painted"))
            };
            let row = bounds("workspace-picker-row-T1");
            let back = bounds("workspace-picker-back");
            let link = bounds("workspace-picker-another-account");
            let count = bounds("workspace-picker-selected");
            let add = bounds("workspace-picker-add");
            let at = format!("{code} at {width:?}: {back:?} {link:?} {count:?} {add:?}");
            assert_eq!(back.center().y, link.center().y, "{at}");
            // The text box has a fractional height: allow for centring it.
            assert!(
                (back.center().y - count.center().y).abs() <= gpui::px(1.0),
                "{at}"
            );
            assert_eq!(back.left(), row.left(), "{at}");
            assert!(back.right() <= link.left(), "{at}");
            assert!(link.right() <= count.left(), "{at}");
            if add.center().y == back.center().y {
                assert!(count.right() <= add.left(), "{at}");
                assert!((add.right() - row.right()).abs() <= gpui::px(1.0), "{at}");
                assert!(add.size.width < row.size.width / 2.0, "{at}");
            } else {
                assert!(add.bottom() <= back.top(), "{at}");
                assert_eq!(add.left(), row.left(), "{at}");
                assert_eq!(add.right(), row.right(), "{at}");
                assert!((count.right() - row.right()).abs() <= gpui::px(1.0), "{at}");
            }
        }
    }
}
