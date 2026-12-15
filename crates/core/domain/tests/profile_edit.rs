//! editing the own profile and photo: optimistic saves, one refetch when the
//! last write settles, the field definitions loaded once.

use std::path::PathBuf;
use std::sync::Arc;

use domain::test_support::{member, uid};
use domain::{
    CallOutput, Effect, Input, Load, Loaded, Profile, ProfileEdit, ProfileField, ProfileFieldDef,
    ProfileWriteKind, ProviderCall, ProviderError, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    st.self_user = Some(uid("u1"));
    st.members.insert(uid("u1"), member("u1", "Me"));
    st.caps.profile_edit = true;
    st.caps.profile_photo = true;
    st
}

fn profile() -> Profile {
    Profile {
        user: uid("u1"),
        display_name: Arc::from("Me"),
        own_display_name: Default::default(),
        real_name: Arc::from("Me Real"),
        title: Some(Arc::from("Dev")),
        pronouns: None,
        tz: None,
        status: None,
        email: None,
        phone: None,
        fields: vec![ProfileField {
            id: Arc::from("Xf1"),
            label: Arc::from("Team"),
            value: Arc::from("Core"),
        }],
        image: None,
        is_bot: false,
        deleted: false,
    }
}

fn defs() -> Vec<ProfileFieldDef> {
    vec![ProfileFieldDef {
        id: Arc::from("Xf1"),
        label: Arc::from("Team"),
        hint: Arc::from(""),
    }]
}

fn s(v: &str) -> Option<Arc<str>> {
    Some(Arc::from(v))
}

fn count_profile_loads(fx: &[Effect]) -> usize {
    fx.iter()
        .filter(|e| matches!(e, Effect::Load(Load::Profile(x)) if *x == uid("u1")))
        .count()
}

fn ok(call: ProviderCall) -> Input {
    Input::CallFinished {
        call,
        result: Ok(CallOutput::None),
    }
}

fn fail(call: ProviderCall) -> Input {
    Input::CallFinished {
        call,
        result: Err(ProviderError::Other("offline".into())),
    }
}

fn edit() -> ProfileEdit {
    ProfileEdit {
        title: s("Lead"),
        fields: vec![(Arc::from("Xf1"), Arc::from("Platform"))],
        ..Default::default()
    }
}

#[test]
fn edit_profile_loads_the_definitions_once() {
    let mut st = state();
    let fx = reduce(&mut st, Input::EditProfile);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::ProfileFields)))
    );
    assert!(st.profile_field_defs().is_none());
    reduce(&mut st, Input::Loaded(Ok(Loaded::ProfileFields(defs()))));
    assert_eq!(st.profile_field_defs().unwrap().len(), 1);
    let fx = reduce(&mut st, Input::EditProfile);
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::ProfileFields)))
    );
}

#[test]
fn a_failed_definitions_load_is_asked_again() {
    let mut st = state();
    reduce(&mut st, Input::EditProfile);
    reduce(
        &mut st,
        Input::Loaded(Err((Load::ProfileFields, ProviderError::Other("x".into())))),
    );
    assert!(st.profile_field_defs().is_none());
    assert!(st.profile_field_defs_failed());
    let fx = reduce(&mut st, Input::EditProfile);
    assert!(!st.profile_field_defs_failed(), "loading again");
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::ProfileFields)))
    );
}

#[test]
fn definitions_are_capped() {
    let mut st = state();
    let many: Vec<_> = (0..80)
        .map(|i| ProfileFieldDef {
            id: Arc::from(format!("X{i}")),
            label: Arc::from("l"),
            hint: Arc::from(""),
        })
        .collect();
    reduce(&mut st, Input::Loaded(Ok(Loaded::ProfileFields(many))));
    assert_eq!(
        st.profile_field_defs().unwrap().len(),
        domain::MAX_PROFILE_FIELD_DEFS
    );
}

#[test]
fn caps_off_sends_nothing() {
    let mut st = state();
    st.caps.profile_edit = false;
    st.caps.profile_photo = false;
    for input in [
        Input::EditProfile,
        Input::SaveProfile(edit()),
        Input::SetPhoto(PathBuf::from("/tmp/a.png")),
        Input::RemovePhoto,
    ] {
        let fx = reduce(&mut st, input);
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::Call(_) | Effect::Load(_))),
            "{fx:?}"
        );
    }
    assert!(!st.profile_saving());
    assert!(!st.photo_busy());
}

#[test]
fn nothing_is_sent_without_a_self_user() {
    let mut st = state();
    st.self_user = None;
    let fx = reduce(&mut st, Input::SaveProfile(edit()));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Call(_))));
}

#[test]
fn save_is_optimistic_and_refetches_once_when_settled() {
    let mut st = state();
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let mut e = edit();
    e.display_name = s("Ana");
    e.pronouns = s("she/her");
    let fx = reduce(&mut st, Input::SaveProfile(e.clone()));
    assert!(
        fx.iter()
            .any(|x| matches!(x, Effect::Call(ProviderCall::SetProfile(_))))
    );
    assert!(st.profile_saving());
    let p = st.profiles.get(&uid("u1")).unwrap();
    assert_eq!(&*p.display_name, "Ana");
    assert_eq!(p.title.as_deref(), Some("Lead"));
    assert_eq!(p.pronouns.as_deref(), Some("she/her"));
    assert_eq!(&*p.fields[0].value, "Platform");
    assert_eq!(&*st.members[&uid("u1")].display_name, "Ana");
    assert_eq!(st.members[&uid("u1")].title.as_deref(), Some("Lead"));

    let fx = reduce(&mut st, ok(ProviderCall::SetProfile(e)));
    assert_eq!(count_profile_loads(&fx), 1);
    assert!(!st.profile_saving());
    assert!(st.profile_write_failed().is_none());
}

#[test]
fn empty_value_removes_a_field_and_a_new_one_takes_its_label_from_the_defs() {
    let mut st = state();
    reduce(
        &mut st,
        Input::Loaded(Ok(Loaded::ProfileFields(vec![ProfileFieldDef {
            id: Arc::from("Xf2"),
            label: Arc::from("Office"),
            hint: Arc::from(""),
        }]))),
    );
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let e = ProfileEdit {
        fields: vec![
            (Arc::from("Xf1"), Arc::from("")),
            (Arc::from("Xf2"), Arc::from("Madrid")),
        ],
        ..Default::default()
    };
    reduce(&mut st, Input::SaveProfile(e));
    let p = st.profiles.get(&uid("u1")).unwrap();
    assert_eq!(p.fields.len(), 1);
    assert_eq!(&*p.fields[0].label, "Office");
    assert_eq!(&*p.fields[0].value, "Madrid");
}

#[test]
fn a_failed_save_flags_and_refetches() {
    let mut st = state();
    let e = edit();
    reduce(&mut st, Input::SaveProfile(e.clone()));
    let fx = reduce(&mut st, fail(ProviderCall::SetProfile(e)));
    assert_eq!(count_profile_loads(&fx), 1);
    assert_eq!(st.profile_write_failed(), Some(ProfileWriteKind::Save));
    // The next write clears the flag.
    reduce(&mut st, Input::SaveProfile(edit()));
    assert!(st.profile_write_failed().is_none());
}

#[test]
fn two_saves_refetch_only_after_the_last_answer() {
    let mut st = state();
    reduce(&mut st, Input::SaveProfile(edit()));
    reduce(&mut st, Input::SaveProfile(edit()));
    let fx = reduce(&mut st, ok(ProviderCall::SetProfile(edit())));
    assert_eq!(count_profile_loads(&fx), 0);
    assert!(st.profile_saving());
    let fx = reduce(&mut st, ok(ProviderCall::SetProfile(edit())));
    assert_eq!(count_profile_loads(&fx), 1);
}

#[test]
fn photo_writes_are_not_optimistic_and_refetch() {
    let mut st = state();
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let path = PathBuf::from("/tmp/a.png");
    let fx = reduce(&mut st, Input::SetPhoto(path.clone()));
    assert!(
        fx.iter()
            .any(|x| matches!(x, Effect::Call(ProviderCall::SetPhoto(_))))
    );
    assert!(st.photo_busy());
    assert!(st.profiles.get(&uid("u1")).unwrap().image.is_none());
    let fx = reduce(&mut st, ok(ProviderCall::SetPhoto(path.clone())));
    assert_eq!(count_profile_loads(&fx), 1);
    assert!(!st.photo_busy());

    reduce(&mut st, Input::RemovePhoto);
    assert!(st.photo_busy());
    let fx = reduce(&mut st, fail(ProviderCall::RemovePhoto));
    assert_eq!(count_profile_loads(&fx), 1);
    assert_eq!(
        st.profile_write_failed(),
        Some(ProfileWriteKind::RemovePhoto)
    );

    reduce(&mut st, Input::SetPhoto(path.clone()));
    reduce(&mut st, fail(ProviderCall::SetPhoto(path)));
    assert_eq!(st.profile_write_failed(), Some(ProfileWriteKind::Photo));
}

#[test]
fn a_failed_save_restores_the_member_names_from_the_refetch() {
    let mut st = state();
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let e = ProfileEdit {
        display_name: s("Ana"),
        real_name: s("Ana Real"),
        title: s("Lead"),
        ..Default::default()
    };
    reduce(&mut st, Input::SaveProfile(e.clone()));
    assert_eq!(&*st.members[&uid("u1")].display_name, "Ana");
    reduce(&mut st, fail(ProviderCall::SetProfile(e)));
    let fx = reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let m = &st.members[&uid("u1")];
    assert_eq!(&*m.display_name, "Me");
    assert_eq!(&*m.real_name, "Me Real");
    assert_eq!(m.title.as_deref(), Some("Dev"));
    assert!(
        fx.iter()
            .any(|x| matches!(x, Effect::Changed(domain::Changed::Members)))
    );
}

#[test]
fn an_empty_display_name_shows_the_real_name_then_the_handle() {
    let mut st = state();
    st.members.get_mut(&uid("u1")).unwrap().handle = Arc::from("me.h");
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let e = ProfileEdit {
        display_name: s(""),
        ..Default::default()
    };
    reduce(&mut st, Input::SaveProfile(e));
    let p = st.profiles.get(&uid("u1")).unwrap();
    assert_eq!(&*p.display_name, "Me Real");
    assert_eq!(&*p.own_display_name, "");
    assert_eq!(&*st.members[&uid("u1")].display_name, "Me Real");
    let e = ProfileEdit {
        display_name: s(""),
        real_name: s(""),
        ..Default::default()
    };
    reduce(&mut st, Input::SaveProfile(e));
    assert_eq!(&*st.profiles[&uid("u1")].display_name, "me.h");
    assert_eq!(&*st.members[&uid("u1")].display_name, "me.h");
}

#[test]
fn a_photo_refetch_does_not_overwrite_a_save_in_flight() {
    let mut st = state();
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let e = ProfileEdit {
        display_name: s("Ana"),
        title: s("Lead"),
        pronouns: s("she/her"),
        fields: vec![(Arc::from("Xf1"), Arc::from("Platform"))],
        ..Default::default()
    };
    reduce(&mut st, Input::SaveProfile(e));
    // A stale answer (e.g. a photo write settling) lands while the save is out.
    reduce(&mut st, Input::Loaded(Ok(Loaded::Profile(profile()))));
    let p = &st.profiles[&uid("u1")];
    assert_eq!(&*p.display_name, "Ana");
    assert_eq!(p.title.as_deref(), Some("Lead"));
    assert_eq!(p.pronouns.as_deref(), Some("she/her"));
    assert_eq!(&*p.fields[0].value, "Platform");
    assert_eq!(&*st.members[&uid("u1")].display_name, "Ana");
}
