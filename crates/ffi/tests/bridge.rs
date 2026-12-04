use parla_ffi::ParlaCore;
use serde_json::Value;

fn core() -> (tempfile::TempDir, std::sync::Arc<ParlaCore>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let core = ParlaCore::new(dir.path().display().to_string()).expect("open core");
    (dir, core)
}

#[test]
fn opens_the_data_directory_and_reports_the_linked_version() {
    let (dir, core) = core();
    let info = core.info();
    assert_eq!(info.name, "Parla");
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.platform, std::env::consts::OS);
    assert_eq!(info.data_dir, dir.path().display().to_string());
    assert!(dir.path().join("settings.json").is_file());
    assert_eq!(
        core.ping(),
        format!("pong from Parla {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn settings_json_is_a_parseable_object() {
    let (_dir, core) = core();
    let settings: Value = serde_json::from_str(&core.settings_json().unwrap()).unwrap();
    assert!(settings.is_object());
    assert!(settings["theme"]["mode"].is_string());
}

#[test]
fn writes_a_setting_without_dropping_the_others() {
    let (_dir, core) = core();
    core.set_setting("/theme/mode".into(), "\"dark\"".into())
        .expect("write setting");
    let settings: Value = serde_json::from_str(&core.settings_json().unwrap()).unwrap();
    assert_eq!(settings["theme"]["mode"], "dark");
    assert_eq!(settings["theme"]["light"], "Parla Light");
}

#[test]
fn workspace_summary_layers_the_workspace_file() {
    let (dir, core) = core();
    let workspace = dir.path().join("workspaces/slack/T1.json");
    std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
    std::fs::write(&workspace, r#"{"theme":{"mode":"light"}}"#).unwrap();

    let summary = core.workspace("slack/T1".into()).expect("workspace");
    assert_eq!(summary.key, "slack/T1");
    assert_eq!(summary.provider, "slack");
    assert_eq!(summary.id, "T1");
    let settings: Value = serde_json::from_str(&summary.settings_json).unwrap();
    assert_eq!(settings["theme"]["mode"], "light");
}

#[test]
fn rejects_a_bad_workspace_key() {
    let (_dir, core) = core();
    let error = core.workspace("not-a-key".into()).unwrap_err();
    assert!(error.to_string().contains("workspace key"));
}

#[test]
fn rejects_a_bad_settings_pointer_or_value() {
    let (_dir, core) = core();
    assert!(
        core.set_setting("theme/mode".into(), "\"dark\"".into())
            .is_err()
    );
    assert!(
        core.set_setting("/theme/mode".into(), "not json".into())
            .is_err()
    );
    assert!(core.set_setting("/".into(), "\"dark\"".into()).is_err());
}
