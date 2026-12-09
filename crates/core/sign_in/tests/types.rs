use sign_in::{AddState, Capability, RefreshOutcome, SignInError, SignInInsets, SignInText};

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
