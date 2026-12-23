use std::path::PathBuf;

#[test]
fn data_and_cache_dirs_honour_env() {
    // Single test: it mutates process env.
    unsafe {
        std::env::set_var("PARLA_DATA_DIR", "/tmp/parla-data-x");
        std::env::set_var("PARLA_CACHE_DIR", "/tmp/parla-cache-x");
    }
    assert_eq!(
        settings::paths::data_dir(),
        PathBuf::from("/tmp/parla-data-x")
    );
    assert_eq!(
        settings::paths::cache_dir(),
        PathBuf::from("/tmp/parla-cache-x")
    );
    unsafe {
        std::env::remove_var("PARLA_DATA_DIR");
        std::env::remove_var("PARLA_CACHE_DIR");
    }
    assert!(settings::paths::data_dir().ends_with("parla"));
    assert!(settings::paths::cache_dir().ends_with("parla"));
}

#[test]
fn file_io_is_a_default_feature() {
    // The desktop app relies on `fs` (config dirs and watching); only the web build turns it off.
    const { assert!(cfg!(feature = "fs")) };
}

#[test]
fn every_provider_names_its_keychain_item_the_same_way() {
    assert_eq!(
        settings::WorkspaceKey::new("fake", "W1").keychain_url(),
        "parla://account/fake/W1"
    );
    assert_eq!(
        settings::WorkspaceKey::new("other", "W1").keychain_url(),
        "parla://account/other/W1"
    );
}
