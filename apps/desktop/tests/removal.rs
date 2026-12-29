//! Removing one workspace and "Delete all data", against scratch dirs only.

use crate::support::*;
use gpui::{AppContext as _, TestAppContext};

fn media(e: &Env, id: &str) -> std::path::PathBuf {
    e.cache.join("media/fake").join(id)
}

#[gpui::test]
async fn remove_wipes_one_workspace_only(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    for id in ["w1", "w2"] {
        std::fs::create_dir_all(media(&e, id)).unwrap();
        std::fs::write(media(&e, id).join("a.bin"), b"x").unwrap();
    }
    std::fs::create_dir_all(e.config.join("workspaces/fake")).unwrap();
    let settings_file = e.config.join("workspaces/fake/w1.json");
    std::fs::write(&settings_file, "{}").unwrap();
    let (p1, p2) = (e.sqlite.path(&key("w1")), e.sqlite.path(&key("w2")));
    assert!(p1.exists() && p2.exists());

    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    task.await.unwrap();

    assert!(!p1.exists(), "database gone");
    assert!(p2.exists(), "other database intact");
    assert!(!media(&e, "w1").exists(), "media cache gone");
    assert!(media(&e, "w2").join("a.bin").exists());
    assert!(settings_file.exists(), "the settings file stays");
    let left: Vec<_> = e.registry.accounts().into_iter().map(|(_, k)| k).collect();
    assert_eq!(left, vec![key("w2"), key("w3")]);
    w.read_with(cx, |w, _| {
        assert_eq!(w.sessions().count(), 2);
        assert!(w.session(&key("w1")).is_none());
        assert_eq!(w.active(), Some(&key("w2")), "another workspace takes over");
    });
}

#[gpui::test]
async fn delete_all_data_keeps_config(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    std::fs::create_dir_all(media(&e, "w1")).unwrap();
    std::fs::write(e.data.join("state.json"), "{}").unwrap();
    let task = w.update(cx, |w, cx| w.delete_all(cx));
    task.await.unwrap();

    assert!(!e.data.exists(), "data dir gone");
    assert!(!e.cache.exists(), "cache dir gone");
    assert!(e.config.join("settings.json").exists(), "config stays");
    assert!(e.registry.accounts().is_empty());
    w.read_with(cx, |w, _| {
        assert_eq!(w.sessions().count(), 0);
        assert_eq!(w.active(), None);
    });
}

/// Writes a keymap, a theme and an installed plugin beside `settings.json`.
fn config_files(e: &Env) {
    std::fs::write(e.config.join("keymap.json"), "[]").unwrap();
    std::fs::create_dir_all(e.config.join("themes")).unwrap();
    std::fs::write(e.config.join("themes/mine.json"), "{}").unwrap();
    std::fs::create_dir_all(e.config.join("plugins/acme/1.0.0")).unwrap();
    std::fs::write(e.config.join("plugins/acme/1.0.0/plugin.wasm"), b"x").unwrap();
}

#[gpui::test]
async fn delete_all_without_settings_keeps_them_but_removes_plugins(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    config_files(&e);
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(false, cx));
    task.await.unwrap();

    assert!(!e.data.exists(), "data dir gone");
    assert!(e.config.join("settings.json").exists(), "settings stay");
    assert!(e.config.join("keymap.json").exists(), "keymap stays");
    assert!(e.config.join("themes/mine.json").exists(), "themes stay");
    assert!(!e.config.join("plugins").exists(), "plugins go");
}

#[gpui::test]
async fn delete_all_withdraws_cloud_ai_consent_even_when_settings_stay(cx: &mut TestAppContext) {
    let e = env(
        cx,
        r#"{ "ai": { "enabled": true, "provider": "anthropic", "cloud_consent": ["anthropic"], "opted_in": ["fake/W1"],
            "endpoint": "https://api.anthropic.com/v1", "model": "claude-haiku-4-5" } }"#,
    );
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(false, cx));
    task.await.unwrap();

    let text = std::fs::read_to_string(e.config.join("settings.json")).unwrap();
    assert!(!text.contains("cloud_consent"), "{text}");
    assert!(!text.contains("opted_in"), "{text}");
    // The cloud provider and its model go too: back to Ollama's defaults.
    assert!(!text.contains("anthropic"), "{text}");
    assert!(!text.contains("claude"), "{text}");
    assert!(
        text.contains("\"enabled\": true"),
        "other settings stay: {text}"
    );
}

#[gpui::test]
async fn delete_all_resets_google_to_ollama(cx: &mut TestAppContext) {
    let e = env(
        cx,
        r#"{ "ai": { "provider": "google", "cloud_consent": ["google", "openai"], "model": "gemini-2.5-flash" } }"#,
    );
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(false, cx));
    task.await.unwrap();

    let text = std::fs::read_to_string(e.config.join("settings.json")).unwrap();
    assert!(
        !text.contains("google") && !text.contains("gemini"),
        "{text}"
    );
    assert!(!text.contains("openai"), "{text}");
}

#[gpui::test]
async fn delete_all_keeps_a_local_ai_provider(cx: &mut TestAppContext) {
    let e = env(
        cx,
        r#"{ "ai": { "provider": "lmstudio", "endpoint": "http://localhost:1234/v1", "model": "qwen" } }"#,
    );
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(false, cx));
    task.await.unwrap();

    let text = std::fs::read_to_string(e.config.join("settings.json")).unwrap();
    assert!(text.contains("lmstudio") && text.contains("qwen"), "{text}");
}

#[gpui::test]
async fn delete_all_with_settings_removes_them(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    config_files(&e);
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(true, cx));
    task.await.unwrap();

    assert!(!e.data.exists(), "data dir gone");
    assert!(!e.config.join("settings.json").exists(), "settings go");
    assert!(!e.config.join("keymap.json").exists(), "keymap goes");
    assert!(!e.config.join("themes").exists(), "themes go");
    assert!(!e.config.join("plugins").exists(), "plugins go");
}

#[test]
fn export_copies_settings_keymap_and_themes() {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("config"));
    std::fs::create_dir_all(paths.themes_dir.join("nested")).unwrap();
    std::fs::write(&paths.settings, "{\"a\":1}").unwrap();
    std::fs::write(&paths.keymap, "[]").unwrap();
    std::fs::write(paths.themes_dir.join("mine.json"), "{}").unwrap();
    std::fs::write(paths.themes_dir.join("nested/deep.json"), "{}").unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();

    let first = parla::removal::export_settings(&paths, &out).unwrap();
    assert!(first.starts_with(&out));
    assert_eq!(
        std::fs::read_to_string(first.join("settings.json")).unwrap(),
        "{\"a\":1}"
    );
    assert!(first.join("keymap.json").exists());
    assert!(first.join("themes/mine.json").exists());
    assert!(first.join("themes/nested/deep.json").exists());
    // A second export never overwrites the first.
    let second = parla::removal::export_settings(&paths, &out).unwrap();
    assert_ne!(first, second);
    assert!(second.join("settings.json").exists());
}

#[test]
fn export_skips_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("config"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}").unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let to = parla::removal::export_settings(&paths, &out).unwrap();
    assert!(to.join("settings.json").exists());
    assert!(!to.join("keymap.json").exists());
    assert!(!to.join("themes").exists());
}

#[test]
fn unsafe_roots_are_refused() {
    for p in ["/", "", "relative"] {
        assert!(
            parla::removal::remove_dir_all_checked(std::path::Path::new(p)).is_err(),
            "{p}"
        );
    }
    let home = dirs::home_dir().unwrap();
    assert!(parla::removal::remove_dir_all_checked(&home).is_err());
}

#[cfg(unix)]
#[gpui::test]
async fn failed_remove_keeps_the_account_listed(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    // A read-only store dir makes deleting the database fail.
    let store_dir = e.sqlite.path(&key("w1")).parent().unwrap().to_path_buf();
    let rw = std::fs::metadata(&store_dir).unwrap().permissions();
    std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    let result = task.await;
    std::fs::set_permissions(&store_dir, rw).unwrap();
    assert!(result.is_err(), "the removal must fail for this test");
    w.read_with(cx, |w, _| {
        assert!(w.accounts().iter().any(|a| a.key == key("w1")));
    });
}

#[cfg(unix)]
#[gpui::test]
async fn failed_delete_all_refreshes_the_account_list(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    // Every workspace is removed, then deleting the data dir itself fails.
    let parent = e.data.parent().unwrap().to_path_buf();
    let rw = std::fs::metadata(&parent).unwrap().permissions();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o500)).unwrap();
    let task = w.update(cx, |w, cx| w.delete_all(cx));
    let result = task.await;
    std::fs::set_permissions(&parent, rw).unwrap();
    assert!(result.is_err(), "the deletion must fail for this test");
    assert!(
        e.registry.account_infos().is_empty(),
        "accounts were removed"
    );
    w.read_with(cx, |w, _| {
        assert!(w.accounts().is_empty(), "the rail lists what still exists");
    });
}

#[gpui::test]
async fn removing_a_workspace_while_it_starts_keeps_it_removed(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let (registry, data, cache) = (e.registry.clone(), e.data.clone(), e.cache.clone());
    let w = cx.new(|cx| {
        let store: std::sync::Arc<dyn store::Store> =
            std::sync::Arc::new(store::MemoryStore::default());
        parla::workspaces::Workspaces::new(&registry, store, cx).with_dirs(data, cache)
    });
    w.update(cx, |w, cx| w.start(key("w1"), cx));
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    task.await.unwrap();
    settle(cx);
    w.read_with(cx, |w, _| {
        assert!(w.session(&key("w1")).is_none(), "late start dropped");
    });
}

#[gpui::test]
async fn delete_all_turns_semantic_search_off(cx: &mut TestAppContext) {
    let e = env(
        cx,
        r#"{ "ai": { "enabled": true, "provider": "ollama", "embeddings_model": "nomic-embed-text",
            "semantic_search": true } }"#,
    );
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.delete_all_with(false, cx));
    task.await.unwrap();

    let text = std::fs::read_to_string(e.config.join("settings.json")).unwrap();
    assert!(!text.contains("semantic_search"), "{text}");
    assert!(
        text.contains("nomic-embed-text"),
        "a local model stays: {text}"
    );
}

#[gpui::test]
async fn removing_a_workspace_opts_it_out(cx: &mut TestAppContext) {
    let e = env(cx, r#"{ "ai": { "opted_in": ["fake/w1", "fake/w2"] } }"#);
    let w = workspaces(cx, &e);
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    task.await.unwrap();
    settle(cx);
    let left = cx.update(|cx| {
        cx.global::<settings::SettingsStore>()
            .current()
            .ai
            .opted_in
            .clone()
    });
    assert_eq!(left, ["fake/w2"]);
}

fn opted_in(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        cx.global::<settings::SettingsStore>()
            .current()
            .ai
            .opted_in
            .clone()
    })
}

/// The account goes before the media cache: a removal that fails there must
/// still leave a workspace added again opted out.
#[gpui::test]
async fn a_failed_removal_opts_the_workspace_out_first(cx: &mut TestAppContext) {
    let e = env(cx, r#"{ "ai": { "opted_in": ["fake/w1", "fake/w2"] } }"#);
    let w = workspaces(cx, &e);
    // A file where the media directory belongs: that step of the removal fails.
    let dir = media(&e, "w1");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::fs::write(&dir, b"x").unwrap();
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    assert_eq!(opted_in(cx), ["fake/w2"], "before anything is deleted");
    assert!(task.await.is_err());
    settle(cx);
    assert_eq!(opted_in(cx), ["fake/w2"]);
}

/// The workspaces the registry still lists.
fn listed(e: &Env) -> Vec<settings::WorkspaceKey> {
    e.registry.accounts().into_iter().map(|(_, k)| k).collect()
}

#[gpui::test]
async fn a_refused_remove_keeps_the_workspace_and_a_second_one_works(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    let db = e.sqlite.path(&key("w1"));
    e.refusals.refuse(key("w1"));
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    assert!(task.await.is_err(), "the refusal is reported");
    assert!(db.exists(), "its data stays");
    assert_eq!(listed(&e), [key("w1"), key("w2"), key("w3")]);
    // It runs again, so it can be opened and removed again.
    settle(cx);
    w.read_with(cx, |w, _| {
        assert!(w.accounts().iter().any(|a| a.key == key("w1")));
        assert!(w.session(&key("w1")).is_some());
    });

    e.refusals.allow(&key("w1"));
    let task = w.update(cx, |w, cx| w.remove(&key("w1"), cx));
    task.await.unwrap();
    assert!(!db.exists());
    assert_eq!(listed(&e), [key("w2"), key("w3")]);
}

#[gpui::test]
async fn delete_all_keeps_only_the_refused_workspace(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    let db = |id: &str| e.sqlite.path(&key(id));
    // The first one: the others must still go.
    e.refusals.refuse(key("w1"));
    let task = w.update(cx, |w, cx| w.delete_all(cx));
    assert!(task.await.is_err(), "the refusal is reported");
    assert_eq!(listed(&e), [key("w1")]);
    assert!(db("w1").exists(), "the refused one keeps its data");
    assert!(!db("w2").exists() && !db("w3").exists());
    settle(cx);
    w.read_with(cx, |w, _| {
        assert_eq!(w.accounts().len(), 1);
        assert_eq!(w.active(), Some(&key("w1")), "it is shown again");
        assert!(w.session(&key("w1")).is_some());
    });

    e.refusals.allow(&key("w1"));
    let task = w.update(cx, |w, cx| w.delete_all(cx));
    task.await.unwrap();
    assert!(listed(&e).is_empty());
    assert!(!e.data.exists(), "data dir gone");
}
