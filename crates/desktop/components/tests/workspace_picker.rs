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
            });
            let _ = progress.unbounded_send(AddStep {
                id: "T2".into(),
                state: AddState::Failed,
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
