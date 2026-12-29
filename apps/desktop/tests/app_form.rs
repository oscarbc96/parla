//! The dialog an app opens, wired to the workspace: a later step of the same
//! dialog gets what the pickers offer.

use std::sync::Arc;

use crate::support::*;
use domain::test_support::{Call, FakeProvider, cid, conv, member, uid};
use domain::{
    Capabilities, Form, FormField, FormFieldKind, FormFieldValue, FormId, PickKind, ProviderEvent,
};
use gpui::{TestAppContext, VisualTestContext};
use parla::root_view::{Phase, RootView};
use parla::workspaces::WorkspacesHandle;

fn step(kind: FormFieldKind) -> Form {
    Form {
        id: FormId("f1".into()),
        title: "Lunch order".into(),
        submit: None,
        close: None,
        app_name: Some("Canteen".into()),
        custom_emoji: vec![],
        literal_texts: vec![],
        fields: vec![FormField {
            block_id: "who".into(),
            action_id: "who-a".into(),
            label: "Deliver to".into(),
            optional: false,
            hint: None,
            kind,
        }],
    }
}

fn click(cx: &mut VisualTestContext, sel: &'static str) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    settle(cx);
}

#[gpui::test]
fn a_picker_that_comes_with_a_later_step_offers_the_people(cx: &mut TestAppContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            interactive_controls: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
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

    e.providers[0].open_form(step(FormFieldKind::Text {
        multiline: false,
        format: Default::default(),
        placeholder: None,
        initial: None,
    }));
    settle(cx);
    e.providers[0].push_event(ProviderEvent::FormUpdated(step(FormFieldKind::Pick {
        what: PickKind::Person,
        multiple: false,
        placeholder: None,
        initial: vec![],
        current: false,
    })));
    settle(cx);

    click(cx, "app-form-field-0");
    click(cx, "app-form-option-0-0");
    click(cx, "app-form-submit");
    let sent: Vec<Vec<FormFieldValue>> = e.providers[0]
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::SubmitForm { values, .. } => Some(values.into_iter().map(|v| v.value).collect()),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [vec![FormFieldValue::Picked(vec!["u1".into()])]]);
}
