//! The dialog an app opens: fields, required markers, errors, submit, cancel.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{AppFormDialog, AppFormEvent};
use domain::{ControlOption, Form, FormField, FormFieldKind, FormFieldValue, FormId};
use gpui::{Entity, TestAppContext, VisualTestContext};

fn field(block: &str, label: &str, optional: bool, kind: FormFieldKind) -> FormField {
    FormField {
        block_id: block.into(),
        action_id: format!("{block}-a").into(),
        label: label.into(),
        optional,
        hint: None,
        kind,
    }
}

fn form() -> Form {
    Form {
        id: FormId("f1".into()),
        title: "Create ticket".into(),
        submit: None,
        close: None,
        app_name: Some("Tickets".into()),
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: vec![
            field(
                "title",
                "Title",
                false,
                FormFieldKind::Text {
                    multiline: false,
                    placeholder: None,
                    initial: Some("Bug".into()),
                },
            ),
            field(
                "prio",
                "Priority",
                true,
                FormFieldKind::Select {
                    options: vec![
                        ControlOption {
                            label: "Low".into(),
                            value: "low".into(),
                        },
                        ControlOption {
                            label: "High".into(),
                            value: "high".into(),
                        },
                    ],
                    placeholder: None,
                    initial: None,
                },
            ),
        ],
    }
}

fn open(
    cx: &mut TestAppContext,
    errors: Vec<(Arc<str>, Arc<str>)>,
    submitting: bool,
) -> (
    Entity<AppFormDialog>,
    Rc<RefCell<Vec<AppFormEvent>>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let ev = events.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, cx| AppFormDialog::new(form(), errors, submitting, cx));
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &AppFormEvent, _| {
            ev.borrow_mut().push(e.clone())
        })
    });
    std::mem::forget(sub);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (view, events, vcx)
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let b = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn submit_sends_the_typed_values(cx: &mut TestAppContext) {
    let (_view, events, vcx) = open(cx, vec![], false);
    click(vcx, "app-form-submit");
    let got = events.borrow();
    let [AppFormEvent::Submit(values)] = got.as_slice() else {
        panic!("one submit, got {got:?}");
    };
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].block_id.as_ref(), "title");
    assert_eq!(values[0].value, FormFieldValue::Text("Bug".into()));
    assert_eq!(values[1].value, FormFieldValue::Empty);
}

#[gpui::test]
fn choosing_an_option_is_submitted(cx: &mut TestAppContext) {
    let (_view, events, vcx) = open(cx, vec![], false);
    click(vcx, "app-form-field-1");
    click(vcx, "app-form-option-1-1");
    click(vcx, "app-form-submit");
    let got = events.borrow();
    let [AppFormEvent::Submit(values)] = got.as_slice() else {
        panic!("one submit, got {got:?}");
    };
    assert_eq!(
        values[1].value,
        FormFieldValue::Option(ControlOption {
            label: "High".into(),
            value: "high".into()
        })
    );
}

#[gpui::test]
fn cancel_closes(cx: &mut TestAppContext) {
    let (_view, events, vcx) = open(cx, vec![], false);
    click(vcx, "app-form-cancel");
    assert_eq!(events.borrow().as_slice(), [AppFormEvent::Close]);
}

#[gpui::test]
fn a_submit_in_flight_cannot_be_repeated(cx: &mut TestAppContext) {
    let (_view, events, vcx) = open(cx, vec![], true);
    click(vcx, "app-form-submit");
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn required_fields_are_marked_and_errors_shown(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = open(cx, vec![("title".into(), "Too short".into())], false);
    assert!(vcx.debug_bounds("app-form-required-0").is_some());
    assert!(vcx.debug_bounds("app-form-required-1").is_none());
    assert!(vcx.debug_bounds("app-form-error-0").is_some());
    assert!(vcx.debug_bounds("app-form-error-1").is_none());
}

fn date_form() -> Form {
    Form {
        id: FormId("f2".into()),
        title: "Pick".into(),
        submit: None,
        close: None,
        app_name: None,
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: vec![field(
            "due",
            "Due",
            false,
            FormFieldKind::Date {
                initial: Some("2030-01-15".into()),
            },
        )],
    }
}

#[gpui::test]
fn enter_in_a_one_line_field_submits(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let (view, events, vcx) = open(cx, vec![], false);
    vcx.update(|window, cx| {
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    vcx.simulate_keystrokes("enter");
    let got = events.borrow();
    assert!(
        matches!(got.as_slice(), [AppFormEvent::Submit(_)]),
        "one submit, got {got:?}"
    );
}

#[gpui::test]
fn a_changed_field_kind_rebuilds_only_that_slot(cx: &mut TestAppContext) {
    let (view, _events, vcx) = open(cx, vec![], false);
    let mut next = form();
    next.fields[1] = field(
        "prio",
        "Priority",
        true,
        FormFieldKind::Text {
            multiline: false,
            placeholder: None,
            initial: Some("urgent".into()),
        },
    );
    vcx.update(|_, cx| view.update(cx, |d, cx| d.sync(&next, &[], false, cx)));
    let values = vcx.update(|_, cx| view.read(cx).values(cx));
    assert_eq!(values[0].value, FormFieldValue::Text("Bug".into()));
    assert_eq!(values[1].value, FormFieldValue::Text("urgent".into()));
}

#[gpui::test]
fn a_calendar_day_is_picked_with_the_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let ev = events.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, cx| AppFormDialog::new(date_form(), vec![], false, cx));
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &AppFormEvent, _| {
            ev.borrow_mut().push(e.clone())
        })
    });
    std::mem::forget(sub);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-field-0");
    // A press focuses the day (a day is a tab stop); Enter then picks it.
    let day = vcx
        .debug_bounds("app-form-date-day-2030-01-20")
        .expect("the day is drawn");
    vcx.simulate_mouse_down(
        day.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let values = vcx.update(|_, cx| view.read(cx).values(cx));
    assert_eq!(values[0].value, FormFieldValue::Date("2030-01-20".into()));
}

fn lunch_form() -> Form {
    let text = FormFieldKind::Text {
        multiline: false,
        placeholder: None,
        initial: None,
    };
    let select = FormFieldKind::Select {
        options: vec![
            ControlOption {
                label: "Tea :bento:".into(),
                value: "tea".into(),
            },
            ControlOption {
                label: "Soup :bento:".into(),
                value: "soup".into(),
            },
        ],
        placeholder: Some("Pick one".into()),
        initial: None,
    };
    Form {
        id: FormId("f3".into()),
        title: "Lunch :bento:".into(),
        submit: Some("Order :bento:".into()),
        close: Some("Skip :bento:".into()),
        app_name: None,
        custom_emoji: vec!["bento".into()],
        literal_texts: vec!["Soup :bento:".into()],
        fields: vec![
            field("dish", "Dish :bento:", true, text),
            field("side", "Side :bento:", true, select),
        ],
    }
}

#[gpui::test]
fn custom_emoji_are_read_by_name_unless_emoji_are_off(cx: &mut TestAppContext) {
    let (view, _events, vcx) = open(cx, vec![], false);
    vcx.update(|_, cx| view.update(cx, |d, cx| d.sync(&lunch_form(), &[], false, cx)));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-field-1");
    let nodes = crate::common::a11y_nodes(vcx);
    for (role, name) in [
        ("Dialog", "Lunch bento"),
        ("Button", "Side bento: Pick one"),
        ("Button", "Order bento"),
        ("Button", "Skip bento"),
        ("MenuItem", "Tea bento"),
        ("MenuItem", "Soup :bento:"),
    ] {
        assert!(
            crate::common::has_node(&nodes, role, name),
            "no {role} named {name:?} in {nodes:?}"
        );
    }
    assert!(
        nodes.iter().any(|(_, l)| l == "Dish bento"),
        "no text field named \"Dish bento\" in {nodes:?}"
    );
}
