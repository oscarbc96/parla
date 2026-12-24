#![cfg(target_os = "linux")]

use std::path::Path;

use vaapi::Libva;

#[test]
fn missing_library_is_an_error_not_a_panic() {
    let missing = Path::new("/nonexistent/libva.so.2");
    let drm = Path::new("/nonexistent/libva-drm.so.2");
    assert!(Libva::load_from(missing, drm).is_err());
}

#[test]
fn library_without_the_symbols_is_an_error() {
    // libc is always present and has none of the va* symbols.
    let libc = Path::new("libc.so.6");
    let err = Libva::load_from(libc, libc).err().expect("must fail");
    assert!(
        err.to_string().contains("vaInitialize") || err.to_string().contains("vaGetDisplayDRM")
    );
}
