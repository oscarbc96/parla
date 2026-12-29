//! App controls, forms and shortcuts: reducer state and provider calls.

use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, cid, member, mid, uid};
use domain::{
    AppShortcut, CallOutput, Changed, ControlInput, ControlOption, ControlRef, Effect, Form,
    FormField, FormFieldKind, FormFieldValue, FormId, FormOutcome, FormValue, Input,
    InteractFailure, Load, Loaded, ProviderCall, ProviderError, ProviderEvent, ShortcutScope,
    WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    st.self_user = Some(uid("u1"));
    st.members.insert(uid("u1"), member("u1", "Me"));
    st
}

fn form(id: &str, title: &str) -> Form {
    Form {
        id: FormId(id.into()),
        title: title.into(),
        submit: Some("Send".into()),
        close: None,
        fields: vec![FormField {
            block_id: "b1".into(),
            action_id: "a1".into(),
            label: "Name".into(),
            optional: false,
            hint: None,
            kind: FormFieldKind::Text {
                multiline: false,
                format: Default::default(),
                placeholder: None,
                initial: None,
            },
        }],
        app_name: None,
        custom_emoji: vec![],
        literal_texts: vec![],
    }
}

fn cref() -> Arc<ControlRef> {
    Arc::new(ControlRef {
        action_id: "go".into(),
        block_id: "b".into(),
        payload: "{}".into(),
        container: "{}".into(),
    })
}

fn shortcut(id: &str, scope: ShortcutScope) -> AppShortcut {
    AppShortcut {
        id: id.into(),
        app_id: "A1".into(),
        app_name: "Tool".into(),
        name: id.into(),
        description: None,
        scope,
    }
}

fn values() -> Vec<FormValue> {
    vec![FormValue {
        block_id: "b1".into(),
        action_id: "a1".into(),
        value: FormFieldValue::Text("Ana".into()),
    }]
}

fn calls(fx: &[Effect]) -> Vec<&ProviderCall> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Call(c) => Some(c),
            _ => None,
        })
        .collect()
}

#[test]
fn form_opened_replaces_and_updated_matches_id() {
    let mut s = state();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v1", "One"))),
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::Interact)))
    );
    assert_eq!(&*s.interact.form.as_ref().unwrap().title, "One");
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v2", "Two"))),
    );
    assert_eq!(s.interact.form.as_ref().unwrap().id, FormId("v2".into()));
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormUpdated(form("v2", "Two b"))),
    );
    assert_eq!(&*s.interact.form.as_ref().unwrap().title, "Two b");
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormUpdated(form("v9", "Other"))),
    );
    assert_eq!(&*s.interact.form.as_ref().unwrap().title, "Two b");
}

#[test]
fn submit_asks_the_provider_and_closed_clears() {
    let mut s = state();
    assert!(calls(&reduce(&mut s, Input::SubmitForm(values()))).is_empty());
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v1", "One"))),
    );
    let fx = reduce(&mut s, Input::SubmitForm(values()));
    let c = calls(&fx);
    assert!(matches!(c[..], [ProviderCall::SubmitForm { form, .. }] if form.0.as_ref() == "v1"));
    assert!(s.interact.submitting);
    // A second submit while one is in flight is ignored.
    assert!(calls(&reduce(&mut s, Input::SubmitForm(values()))).is_empty());
    let call = c[0].clone();
    reduce(
        &mut s,
        Input::CallFinished {
            call,
            result: Ok(CallOutput::Form(FormOutcome::Closed)),
        },
    );
    assert!(s.interact.form.is_none());
    assert!(!s.interact.submitting);
}

fn submit_call() -> ProviderCall {
    ProviderCall::SubmitForm {
        form: FormId("v1".into()),
        values: values(),
    }
}

#[test]
fn submit_errors_are_kept_and_replaced_swaps_the_form() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v1", "One"))),
    );
    reduce(
        &mut s,
        Input::CallFinished {
            call: submit_call(),
            result: Ok(CallOutput::Form(FormOutcome::Errors(vec![(
                "b1".into(),
                "Too short".into(),
            )]))),
        },
    );
    assert_eq!(s.interact.form_errors.len(), 1);
    assert!(s.interact.form.is_some());
    reduce(
        &mut s,
        Input::CallFinished {
            call: submit_call(),
            result: Ok(CallOutput::Form(FormOutcome::Replaced(form("v3", "Next")))),
        },
    );
    assert_eq!(&*s.interact.form.as_ref().unwrap().title, "Next");
    assert!(s.interact.form_errors.is_empty());
}

#[test]
fn failed_submit_keeps_the_form_and_flags_a_failure() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v1", "One"))),
    );
    reduce(
        &mut s,
        Input::CallFinished {
            call: submit_call(),
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert!(s.interact.form.is_some());
    assert_eq!(s.interact.failure, Some(InteractFailure::Submit));
    reduce(&mut s, Input::DismissInteractFailure);
    assert_eq!(s.interact.failure, None);
}

#[test]
fn close_form_clears() {
    let mut s = state();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::FormOpened(form("v1", "One"))),
    );
    reduce(&mut s, Input::CloseForm);
    assert!(s.interact.form.is_none());
}

#[test]
fn press_needs_the_capability_and_failure_is_flagged() {
    let mut s = state();
    let input = Input::PressControl {
        message: mid("C1", "1.0"),
        control: cref(),
        input: ControlInput::Option(ControlOption {
            label: "A".into(),
            value: "a".into(),
        }),
    };
    assert!(calls(&reduce(&mut s, input.clone())).is_empty());
    s.caps.interactive_controls = true;
    let fx = reduce(&mut s, input);
    let c = calls(&fx)[0].clone();
    assert!(matches!(c, ProviderCall::PressControl { .. }));
    reduce(
        &mut s,
        Input::CallFinished {
            call: c,
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert_eq!(s.interact.failure, Some(InteractFailure::Press));
}

#[test]
fn a_localized_failure_keeps_the_providers_text_until_dismissed() {
    let mut s = state();
    s.caps.interactive_controls = true;
    let input = Input::PressControl {
        message: mid("C1", "1.0"),
        control: cref(),
        input: ControlInput::Press,
    };
    let fx = reduce(&mut s, input.clone());
    let text = i18n::LocalizedText::new("native", "interact-expired");
    reduce(
        &mut s,
        Input::CallFinished {
            call: calls(&fx)[0].clone(),
            result: Err(ProviderError::Localized(text.clone())),
        },
    );
    assert_eq!(s.interact.failure_message, Some(text));
    reduce(&mut s, Input::DismissInteractFailure);
    assert_eq!(s.interact.failure_message, None);
    let fx = reduce(&mut s, input);
    reduce(
        &mut s,
        Input::CallFinished {
            call: calls(&fx)[0].clone(),
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert_eq!(s.interact.failure_message, None);
}

#[test]
fn shortcuts_load_replaces_the_list() {
    let mut s = state();
    assert!(reduce(&mut s, Input::LoadAppShortcuts).is_empty());
    s.caps.app_shortcuts = true;
    let fx = reduce(&mut s, Input::LoadAppShortcuts);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::AppShortcuts)))
    );
    for list in [
        vec![
            shortcut("a", ShortcutScope::Message),
            shortcut("b", ShortcutScope::Global),
        ],
        vec![shortcut("c", ShortcutScope::Global)],
    ] {
        reduce(&mut s, Input::Loaded(Ok(Loaded::AppShortcuts(list))));
    }
    assert_eq!(s.interact.shortcuts.len(), 1);
    assert_eq!(&*s.interact.shortcuts[0].id, "c");
}

#[test]
fn run_shortcut_asks_the_provider_and_failure_is_flagged() {
    let mut s = state();
    let input = Input::RunShortcut {
        shortcut: shortcut("a", ShortcutScope::Message).into(),
        conversation: cid("C1"),
        message: Some(mid("C1", "1.0")),
    };
    assert!(calls(&reduce(&mut s, input.clone())).is_empty());
    s.caps.app_shortcuts = true;
    let fx = reduce(&mut s, input);
    let c = calls(&fx)[0].clone();
    assert!(matches!(c, ProviderCall::RunShortcut { .. }));
    reduce(
        &mut s,
        Input::CallFinished {
            call: c,
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert_eq!(s.interact.failure, Some(InteractFailure::Run));
}

#[tokio::test]
async fn fake_provider_records_and_answers() {
    use domain::ChatProvider;
    let p = FakeProvider::new("w1", uid("u1"));
    assert!(p.app_shortcuts().await.is_err());
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(domain::Capabilities {
        interactive_controls: true,
        app_shortcuts: true,
        ..Default::default()
    });
    p.set_app_shortcuts(vec![shortcut("a", ShortcutScope::Global)]);
    assert_eq!(p.app_shortcuts().await.unwrap().len(), 1);
    p.set_form_outcome(FormOutcome::Errors(vec![("b1".into(), "no".into())]));
    let out = p
        .submit_form(&FormId("v1".into()), &values())
        .await
        .unwrap();
    assert!(matches!(out, FormOutcome::Errors(_)));
    p.press_control(&mid("C1", "1.0"), &cref(), &ControlInput::Press)
        .await
        .unwrap();
    p.run_shortcut(&shortcut("a", ShortcutScope::Global), &cid("C1"), None)
        .await
        .unwrap();
    let c = p.calls();
    assert!(matches!(c[0], Call::SubmitForm { .. }));
    assert!(matches!(c[1], Call::PressControl { .. }));
    assert!(matches!(c[2], Call::RunShortcut { .. }));
}

#[test]
fn a_second_press_while_one_is_in_flight_does_nothing() {
    let mut s = state();
    s.caps.interactive_controls = true;
    let input = Input::PressControl {
        message: mid("C1", "1.0"),
        control: cref(),
        input: ControlInput::Press,
    };
    let fx = reduce(&mut s, input.clone());
    let first = calls(&fx)[0].clone();
    assert!(s.interact.pending);
    assert!(reduce(&mut s, input.clone()).is_empty());
    // Success clears the slot, so the next press goes through.
    reduce(
        &mut s,
        Input::CallFinished {
            call: first,
            result: Ok(CallOutput::None),
        },
    );
    assert!(!s.interact.pending);
    assert_eq!(calls(&reduce(&mut s, input)).len(), 1);
}

#[test]
fn a_second_shortcut_run_while_one_is_in_flight_does_nothing() {
    let mut s = state();
    s.caps.app_shortcuts = true;
    let input = Input::RunShortcut {
        shortcut: shortcut("a", ShortcutScope::Global).into(),
        conversation: cid("C1"),
        message: None,
    };
    let fx = reduce(&mut s, input.clone());
    let first = calls(&fx)[0].clone();
    assert!(s.interact.pending);
    assert!(reduce(&mut s, input.clone()).is_empty());
    // A failure clears the slot too.
    reduce(
        &mut s,
        Input::CallFinished {
            call: first,
            result: Err(ProviderError::Network("x".into())),
        },
    );
    assert!(!s.interact.pending);
    assert_eq!(calls(&reduce(&mut s, input)).len(), 1);
}

#[test]
fn listed_custom_emoji_become_inline_items() {
    let names = [std::sync::Arc::from("bento")];
    let literal = [std::sync::Arc::from("Soup :bento:")];
    let got =
        domain::custom_emoji_inlines("Dish :bento: at 12:30", &names, &literal).expect("one emoji");
    assert_eq!(got.len(), 3);
    assert!(matches!(&got[1], domain::Inline::Emoji(e) if &*e.shortcode == "bento"));
    assert!(domain::custom_emoji_inlines("Dish :soup:", &names, &literal).is_none());
    assert!(domain::custom_emoji_inlines("Soup :bento:", &names, &literal).is_none());
}
