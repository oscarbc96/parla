//! The dialog an app opens: fields, required markers, errors, submit, cancel.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{AppFormChoices, AppFormDialog, AppFormEvent};
use domain::{ControlOption, Form, FormField, FormFieldKind, FormFieldValue, FormId, PickKind};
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
                    format: Default::default(),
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
                    headings: vec![],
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
    show(cx, form(), errors, submitting)
}

fn show(
    cx: &mut TestAppContext,
    form: Form,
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
        cx.add_window_view(move |_, cx| AppFormDialog::new(form, errors, submitting, cx));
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
            format: Default::default(),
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

#[gpui::test]
fn a_required_field_left_empty_is_not_sent_without_saying_so(cx: &mut TestAppContext) {
    let (view, events, vcx) = open(cx, vec![], false);
    let mut next = form();
    next.fields[1].optional = false;
    vcx.update(|_, cx| view.update(cx, |d, cx| d.sync(&next, &[], false, cx)));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-submit");
    assert!(events.borrow().is_empty());
    assert!(vcx.debug_bounds("app-form-error-1").is_some());
}

fn lunch(kinds: Vec<(&str, bool, FormFieldKind)>) -> Form {
    Form {
        id: FormId("lunch".into()),
        title: "Lunch order".into(),
        submit: None,
        close: None,
        app_name: None,
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: kinds
            .into_iter()
            .map(|(block, optional, kind)| field(block, block, optional, kind))
            .collect(),
    }
}

fn dishes() -> Vec<ControlOption> {
    ["Soup", "Salad"]
        .map(|n| ControlOption {
            label: n.into(),
            value: n.into(),
        })
        .to_vec()
}

fn submitted(
    vcx: &mut VisualTestContext,
    events: &Rc<RefCell<Vec<AppFormEvent>>>,
) -> Vec<FormFieldValue> {
    click(vcx, "app-form-submit");
    let got = events.borrow();
    let Some(AppFormEvent::Submit(values)) = got.last() else {
        panic!("a submit, got {got:?}");
    };
    values.iter().map(|v| v.value.clone()).collect()
}

/// Focuses what is drawn at `sel` and presses Enter.
fn press(vcx: &mut VisualTestContext, sel: &'static str) {
    let b = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    vcx.simulate_mouse_down(b.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn radio_buttons_and_check_boxes_work_by_keyboard(cx: &mut TestAppContext) {
    let form = lunch(vec![
        (
            "size",
            false,
            FormFieldKind::Radio {
                options: dishes(),
                initial: Some("Soup".into()),
            },
        ),
        (
            "extras",
            true,
            FormFieldKind::Checkboxes {
                options: dishes(),
                initial: vec![],
            },
        ),
    ]);
    let (_view, events, vcx) = show(cx, form, vec![], false);
    let [soup, salad] = <[ControlOption; 2]>::try_from(dishes()).unwrap();
    assert_eq!(
        submitted(vcx, &events),
        [FormFieldValue::Option(soup), FormFieldValue::Empty]
    );
    press(vcx, "app-form-option-0-1");
    press(vcx, "app-form-option-1-1");
    assert_eq!(
        submitted(vcx, &events),
        [
            FormFieldValue::Option(salad.clone()),
            FormFieldValue::Options(vec![salad])
        ]
    );
}

#[gpui::test]
fn chosen_items_of_a_multi_select_can_be_removed_and_added(cx: &mut TestAppContext) {
    let form = lunch(vec![(
        "sides",
        false,
        FormFieldKind::MultiSelect {
            options: dishes(),
            headings: vec![],
            placeholder: None,
            initial: vec!["Soup".into()],
        },
    )]);
    let (_view, events, vcx) = show(cx, form, vec![], false);
    click(vcx, "app-form-remove-0-0");
    click(vcx, "app-form-submit");
    assert!(events.borrow().is_empty(), "required and now empty");
    click(vcx, "app-form-add-0");
    click(vcx, "app-form-option-0-1");
    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let salad = dishes().remove(1);
    assert_eq!(
        submitted(vcx, &events),
        [FormFieldValue::Options(vec![salad])]
    );
}

#[gpui::test]
fn a_picker_offers_what_the_workspace_loaded(cx: &mut TestAppContext) {
    let form = lunch(vec![(
        "who",
        false,
        FormFieldKind::Pick {
            what: PickKind::Person,
            multiple: false,
            placeholder: None,
            initial: vec![],
            current: false,
        },
    )]);
    let (view, events, vcx) = show(cx, form, vec![], false);
    let choices = AppFormChoices {
        people: vec![ControlOption {
            label: "Ana".into(),
            value: "U1".into(),
        }],
        ..Default::default()
    };
    vcx.update(|_, cx| view.update(cx, |d, cx| d.set_choices(choices, cx)));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-field-0");
    click(vcx, "app-form-option-0-0");
    assert_eq!(
        submitted(vcx, &events),
        [FormFieldValue::Picked(vec!["U1".into()])]
    );
}

#[gpui::test]
fn a_time_that_is_not_one_is_pointed_out(cx: &mut TestAppContext) {
    let form = lunch(vec![(
        "when",
        true,
        FormFieldKind::Time {
            initial: Some("lunch".into()),
        },
    )]);
    let (_view, events, vcx) = show(cx, form, vec![], false);
    click(vcx, "app-form-submit");
    assert!(events.borrow().is_empty());
    assert!(vcx.debug_bounds("app-form-error-0").is_some());
}

#[gpui::test]
fn a_required_field_that_cannot_be_shown_stops_the_submit(cx: &mut TestAppContext) {
    let form = lunch(vec![("receipt", false, FormFieldKind::Unsupported)]);
    let (_view, events, vcx) = show(cx, form, vec![], false);
    assert!(vcx.debug_bounds("app-form-unsupported-0").is_some());
    assert!(vcx.debug_bounds("app-form-blocked").is_some());
    click(vcx, "app-form-submit");
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn an_optional_field_that_cannot_be_shown_does_not_stop_the_submit(cx: &mut TestAppContext) {
    let form = lunch(vec![("receipt", true, FormFieldKind::Unsupported)]);
    let (_view, events, vcx) = show(cx, form, vec![], false);
    assert!(vcx.debug_bounds("app-form-blocked").is_none());
    assert_eq!(submitted(vcx, &events), []);
}

/// A person picker over thirty people, opened.
fn long_list(cx: &mut TestAppContext) -> (Rc<RefCell<Vec<AppFormEvent>>>, &mut VisualTestContext) {
    let form = lunch(vec![(
        "who",
        false,
        FormFieldKind::Pick {
            what: PickKind::Person,
            multiple: false,
            placeholder: None,
            initial: vec![],
            current: false,
        },
    )]);
    let (view, events, vcx) = show(cx, form, vec![], false);
    let choices = AppFormChoices {
        people: (0..30)
            .map(|i| ControlOption {
                label: format!("Cook {i:02}").into(),
                value: format!("U{i}").into(),
            })
            .collect(),
        ..Default::default()
    };
    vcx.update(|_, cx| view.update(cx, |d, cx| d.set_choices(choices, cx)));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-field-0");
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (events, vcx)
}

fn keys(vcx: &mut VisualTestContext, keystrokes: &str) {
    vcx.simulate_keystrokes(keystrokes);
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn a_long_list_scrolls_to_the_row_the_keyboard_is_on(cx: &mut TestAppContext) {
    let (events, vcx) = long_list(cx);
    keys(vcx, &["down"; 21].join(" "));
    let rows = vcx.debug_bounds("app-form-rows-0").expect("the rows");
    let row = vcx.debug_bounds("app-form-option-0-20").expect("the row");
    assert!(
        row.top() >= rows.top() && row.bottom() <= rows.bottom(),
        "{row:?} is outside {rows:?}"
    );
    keys(vcx, "enter");
    assert_eq!(
        submitted(vcx, &events),
        [FormFieldValue::Picked(vec!["U20".into()])]
    );
}

#[gpui::test]
fn enter_in_the_search_of_a_list_picks_the_first_match(cx: &mut TestAppContext) {
    let (events, vcx) = long_list(cx);
    keys(vcx, "c o o k space 1 7");
    keys(vcx, "enter");
    assert_eq!(
        submitted(vcx, &events),
        [FormFieldValue::Picked(vec!["U17".into()])]
    );
}

#[gpui::test]
fn what_cannot_be_shown_or_sent_is_read_to_screen_readers(cx: &mut TestAppContext) {
    let form = lunch(vec![("receipt", false, FormFieldKind::Unsupported)]);
    let (_view, _events, vcx) = show(cx, form, vec![], false);
    let labels: Vec<String> = crate::common::a11y_nodes(vcx)
        .into_iter()
        .filter(|(role, _)| role == "Label")
        .map(|(_, label)| label)
        .collect();
    assert!(
        labels.iter().any(|l| l.contains("show this field")),
        "{labels:?}"
    );
    assert!(
        labels.iter().any(|l| l.contains("required field")),
        "{labels:?}"
    );
}

fn lunch_form() -> Form {
    let text = FormFieldKind::Text {
        multiline: false,
        format: Default::default(),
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
        headings: vec![],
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

#[gpui::test]
fn custom_emoji_in_radio_check_box_and_multi_select_options_are_read_by_name(
    cx: &mut TestAppContext,
) {
    let options = || {
        ["Tea :bento:", "Soup :bento:"]
            .map(|n| ControlOption {
                label: n.into(),
                value: n.into(),
            })
            .to_vec()
    };
    let mut form = lunch(vec![
        (
            "drink",
            true,
            FormFieldKind::Radio {
                options: options(),
                initial: None,
            },
        ),
        (
            "extras",
            true,
            FormFieldKind::Checkboxes {
                options: options(),
                initial: vec![],
            },
        ),
        (
            "sides",
            true,
            FormFieldKind::MultiSelect {
                options: options(),
                headings: vec![],
                placeholder: None,
                initial: vec!["Tea :bento:".into()],
            },
        ),
    ]);
    form.custom_emoji = vec!["bento".into()];
    form.literal_texts = vec!["Soup :bento:".into()];
    let (_view, _events, vcx) = show(cx, form, vec![], false);
    let nodes = crate::common::a11y_nodes(vcx);
    for (role, name) in [
        ("RadioButton", "Tea bento"),
        ("RadioButton", "Soup :bento:"),
        ("CheckBox", "Tea bento"),
        ("CheckBox", "Soup :bento:"),
        ("Button", "sides: Tea bento"),
        ("Button", "Remove Tea bento"),
    ] {
        assert!(
            crate::common::has_node(&nodes, role, name),
            "no {role} named {name:?} in {nodes:?}"
        );
    }
    click(vcx, "app-form-add-2");
    let nodes = crate::common::a11y_nodes(vcx);
    assert!(
        nodes
            .iter()
            .filter(|(r, l)| r == "CheckBox" && l == "Tea bento")
            .count()
            == 2,
        "the open list reads its rows by name: {nodes:?}"
    );
}

#[gpui::test]
fn an_update_drops_chosen_answers_that_are_no_longer_offered(cx: &mut TestAppContext) {
    let options = |names: &[&str]| {
        names
            .iter()
            .map(|&n| ControlOption {
                label: n.into(),
                value: n.into(),
            })
            .collect::<Vec<_>>()
    };
    let order = |names: &[&str]| {
        let chosen = || vec![Arc::from("Soup"), Arc::from("Salad")];
        lunch(vec![
            (
                "size",
                false,
                FormFieldKind::Radio {
                    options: options(names),
                    initial: Some("Soup".into()),
                },
            ),
            (
                "main",
                false,
                FormFieldKind::Select {
                    options: options(names),
                    headings: vec![],
                    placeholder: None,
                    initial: Some("Soup".into()),
                },
            ),
            (
                "extras",
                true,
                FormFieldKind::Checkboxes {
                    options: options(names),
                    initial: chosen(),
                },
            ),
            (
                "sides",
                true,
                FormFieldKind::MultiSelect {
                    options: options(names),
                    headings: vec![],
                    placeholder: None,
                    initial: chosen(),
                },
            ),
        ])
    };
    let (view, events, vcx) = show(cx, order(&["Soup", "Salad"]), vec![], false);
    let next = order(&["Salad", "Bread"]);
    vcx.update(|_, cx| view.update(cx, |d, cx| d.sync(&next, &[], false, cx)));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "app-form-submit");
    assert!(
        events.borrow().is_empty(),
        "sent answers that are not offered: {:?}",
        events.borrow()
    );
    assert!(vcx.debug_bounds("app-form-error-0").is_some());
    assert!(vcx.debug_bounds("app-form-error-1").is_some());
    press(vcx, "app-form-option-0-1");
    click(vcx, "app-form-field-1");
    click(vcx, "app-form-option-1-1");
    let [salad, bread] = <[ControlOption; 2]>::try_from(options(&["Salad", "Bread"])).unwrap();
    assert_eq!(
        submitted(vcx, &events),
        [
            FormFieldValue::Option(bread.clone()),
            FormFieldValue::Option(bread),
            FormFieldValue::Options(vec![salad.clone()]),
            FormFieldValue::Options(vec![salad]),
        ]
    );
}

/// Controls are not drawn in a form's text, in a table cell either.
#[gpui::test]
fn a_table_in_a_form_has_no_cell_buttons(cx: &mut TestAppContext) {
    let table = domain::Block::Table {
        header: false,
        rows: vec![vec![vec![]]],
        controls: vec![domain::CellControl {
            row: 0,
            cell: 0,
            control: domain::Control::inert("Go", domain::ControlKind::Button),
        }],
    };
    let mut f = form();
    f.fields = vec![field("info", "", true, FormFieldKind::Info([table].into()))];
    let (_view, _events, vcx) = show(cx, f, vec![], false);
    assert!(vcx.debug_bounds("app-control-0").is_none());
}
