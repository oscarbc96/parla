use sign_in::{
    AddState, Candidate, Capability, PLANNED_SERVICES, RefreshOutcome, SignInError, SignInField,
    SignInFieldKind, SignInInsets, SignInText,
};

#[test]
fn plain_text_resolves_to_itself() {
    let l = i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap();
    assert_eq!(SignInText::from("Ada").resolve(&l), "Ada");
    assert_eq!(SignInText::from(String::from("Bo")).resolve(&l), "Bo");
}

#[test]
fn defaults_and_equality() {
    assert_eq!(AddState::default(), AddState::Waiting);
    assert_eq!(SignInInsets::default().top, 0.0);
    assert_eq!(Capability::Messages, Capability::Messages);
    assert_ne!(RefreshOutcome::NeedsUser, RefreshOutcome::Failed);
    assert_eq!(
        SignInError::Failed("x".into()),
        SignInError::Failed(SignInText::Plain("x".into()))
    );
}

mod host {
    use std::rc::Rc;
    use std::sync::Arc;

    use sign_in::host::{HostWindow, LocalizerSource, SignInHost};
    use sign_in::{
        Candidate, HostTask, RefreshStep, SignIn, SignInError, SignInInsets, SignInOption,
        SignInResult, SignInText, overlay_bounds, overlay_top,
    };

    #[test]
    fn overlay_top_sits_below_the_inset_and_the_bar() {
        let bar = sign_in::OVERLAY_BAR_HEIGHT;
        assert_eq!(overlay_top(0.0), bar);
        assert_eq!(overlay_top(32.0), 32.0 + bar);
        assert_eq!(overlay_top(-4.0), bar);
    }

    #[test]
    fn overlay_bounds_fills_what_the_insets_leave() {
        let insets = SignInInsets {
            top: 10.0,
            left: 20.0,
            bottom: 30.0,
        };
        let r = overlay_bounds((800.0, 600.0), 8.0, insets);
        let y = 8.0 + sign_in::OVERLAY_BAR_HEIGHT + 10.0;
        assert_eq!((r.x, r.y), (20.0, y));
        assert_eq!((r.w, r.h), (780.0, 600.0 - y - 30.0));
        // A window smaller than the chrome never goes negative.
        let r = overlay_bounds((10.0, 10.0), 0.0, insets);
        assert_eq!((r.w, r.h), (0.0, 0.0));
    }

    struct NoWindow;
    impl raw_window_handle::HasWindowHandle for NoWindow {
        fn window_handle(
            &self,
        ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
            Err(raw_window_handle::HandleError::Unavailable)
        }
    }
    impl HostWindow for NoWindow {
        fn size(&self) -> (f32, f32) {
            (640.0, 480.0)
        }
    }
    struct Host(NoWindow);
    impl LocalizerSource for Host {
        fn localizer(&self) -> Arc<i18n::Localizer> {
            Arc::new(i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap())
        }
    }
    impl SignInHost for Host {
        fn window(&self) -> &dyn HostWindow {
            &self.0
        }
        fn url_opener(&self) -> Rc<dyn Fn(&str)> {
            Rc::new(|_| {})
        }
    }

    struct Fake;
    impl SignIn for Fake {
        fn provider_name(&self) -> String {
            "Fake".into()
        }
        fn notice(&self) -> Vec<SignInText> {
            Vec::new()
        }
        fn options(&self) -> Vec<SignInOption> {
            Vec::new()
        }
        fn run(
            &self,
            option: &str,
            _: Vec<(String, String)>,
            _: futures::channel::mpsc::UnboundedSender<RefreshStep>,
            host: &dyn SignInHost,
        ) -> HostTask<Result<SignInResult, SignInError>> {
            let size = host.window().size();
            let option = option.to_string();
            Box::pin(async move {
                assert_eq!(size, (640.0, 480.0));
                assert_eq!(option, "go");
                Ok(SignInResult::Workspaces(Vec::<Candidate>::new()))
            })
        }
        fn sign_out(&self, _: &settings::WorkspaceKey) -> HostTask<Result<(), String>> {
            sign_in::host::ready(Ok(()))
        }
    }

    #[test]
    fn a_sign_in_runs_against_a_host_without_a_ui_toolkit() {
        let (tx, _rx) = futures::channel::mpsc::unbounded();
        let host = Host(NoWindow);
        let r = futures::executor::block_on(Fake.run("go", Vec::new(), tx, &host));
        assert!(matches!(r, Ok(SignInResult::Workspaces(v)) if v.is_empty()));
    }
}

#[test]
fn capability_labels_follow_the_language() {
    let all = [
        Capability::Messages,
        Capability::Threads,
        Capability::LiveCalls,
        Capability::Calls,
        Capability::Files,
    ];
    let labels = |code: &str| {
        let l = i18n::Localizer::new(vec![code.parse().unwrap()], &[]).unwrap();
        all.map(|c| c.label(&l))
    };
    assert_eq!(
        labels("en"),
        ["Messages", "Threads", "Live calls", "Calls", "Files"]
    );
    assert_eq!(labels("es")[0], "Mensajes");
    assert_eq!(labels("ca")[0], "Missatges");
}

#[test]
fn capability_ids_are_stable() {
    assert_eq!(Capability::Messages.id(), "messages");
    assert_eq!(Capability::LiveCalls.id(), "live-calls");
}

#[test]
fn initials_take_two_letters() {
    assert_eq!(sign_in::provider_initials("Example"), "Ex");
    assert_eq!(sign_in::provider_initials("North Wind"), "NW");
    assert_eq!(sign_in::provider_initials(""), "");
}

#[test]
fn planned_services_have_unique_ids_and_english_descriptions() {
    let l = i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap();
    let mut ids: Vec<_> = PLANNED_SERVICES.iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), 5);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), PLANNED_SERVICES.len());
    for p in PLANNED_SERVICES {
        let d = p.description(&l);
        assert!(!d.is_empty() && !d.contains(p.id), "{}: {d}", p.id);
    }
}

#[test]
fn a_field_has_a_kind_and_only_secret_is_masked() {
    let f = SignInField {
        id: "address".into(),
        label: "Address".into(),
        kind: SignInFieldKind::Url,
    };
    assert_eq!(f.kind, SignInFieldKind::Url);
    assert_ne!(SignInFieldKind::Text, SignInFieldKind::Secret);
    let masked: Vec<bool> = [
        SignInFieldKind::Text,
        SignInFieldKind::Url,
        SignInFieldKind::Email,
        SignInFieldKind::Secret,
    ]
    .into_iter()
    .map(|k| k == SignInFieldKind::Secret)
    .collect();
    assert_eq!(masked, [false, false, false, true]);
}

#[test]
fn ready_candidates_keeps_only_verified_ones() {
    let cand = |id: &str, ready| Candidate {
        key: settings::WorkspaceKey::new("p", id),
        name: id.into(),
        ready,
    };
    let kept = sign_in::ready_candidates(vec![cand("a", false), cand("b", true)]).unwrap();
    assert_eq!(kept, vec![cand("b", true)]);
    assert_eq!(
        sign_in::ready_candidates(vec![cand("a", false)]),
        Err(SignInText::no_workspace())
    );
    assert_eq!(
        sign_in::ready_candidates(Vec::new()),
        Err(SignInText::no_workspace())
    );
    let l = i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap();
    assert_eq!(
        SignInText::no_workspace().resolve(&l),
        "No workspace could be verified."
    );
}
