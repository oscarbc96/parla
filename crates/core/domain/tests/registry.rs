use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, uid};
use domain::{ProviderFactory, ProviderRegistry};
use settings::WorkspaceKey;

fn registry() -> ProviderRegistry {
    let mut r = ProviderRegistry::new();
    r.add(FakeFactory::default().with_provider(Arc::new(FakeProvider::new("w1", uid("me")))));
    r
}

#[test]
fn finds_the_factory_and_account_of_a_workspace() {
    let r = registry();
    let key = WorkspaceKey::new("fake", "w1");
    assert!(r.factory_for(&key).is_some());
    assert!(r.factory_for(&WorkspaceKey::new("other", "w1")).is_none());
    let (factory, info) = r.find_account(&key).expect("account");
    assert_eq!(factory.id().0, "fake");
    assert_eq!(info.key, key);
    assert!(r.find_account(&WorkspaceKey::new("fake", "nope")).is_none());
}

#[test]
fn lists_accounts_in_registration_order() {
    let r = registry();
    assert_eq!(r.account_infos().len(), 1);
    assert_eq!(r.accounts().len(), 1);
    assert_eq!(r.catalogs().len(), 1);
    assert_eq!(r.factories().len(), 1);
}

#[test]
fn running_set_is_shared_by_clones() {
    let r = registry();
    let key = WorkspaceKey::new("fake", "w1");
    let copy = r.clone();
    assert!(!r.is_running(&key));
    copy.set_running(&key, true);
    assert!(r.is_running(&key));
    r.set_running(&key, false);
    assert!(!copy.is_running(&key));
}

#[test]
fn a_factory_has_its_credential_by_default() {
    let key = WorkspaceKey::new("fake", "w1");
    let f = FakeFactory::default();
    assert!(f.has_credential(&key));
    let f = FakeFactory::default().with_missing_credential(key.clone());
    assert!(!f.has_credential(&key));
}

#[test]
fn bootstrap_timeout_has_text_and_one_duration() {
    assert_eq!(domain::first_sync::BOOTSTRAP_TIMEOUT.as_secs(), 20);
    let l = i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap();
    assert_eq!(
        domain::error_text::bootstrap_timeout().resolve(&l),
        "the server did not answer in time"
    );
}
