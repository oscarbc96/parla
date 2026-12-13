use vaapi::Probe;

#[test]
fn default_probe_offers_nothing() {
    let p = Probe::default();
    assert!(!p.encode && !p.decode && p.driver.is_none() && p.device.is_none());
}

#[test]
fn probe_never_panics() {
    // Whatever this machine has, the call returns; without /dev/dri it must offer nothing.
    let p = vaapi::probe();
    if !std::path::Path::new("/dev/dri").exists() {
        assert_eq!(p, Probe::default());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn directory_without_render_nodes_offers_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(vaapi::probe_in(dir.path()), Probe::default());
    assert_eq!(
        vaapi::probe_in(&dir.path().join("missing")),
        Probe::default()
    );
}
