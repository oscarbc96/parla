//! "Delete all data" leaves only the config directory.

use crate::support::*;
use gpui::TestAppContext;
use store_sqlite::DbId;

#[gpui::test]
async fn delete_all_leaves_only_config(cx: &mut TestAppContext) {
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);

    // Every file kind Parla writes under data_dir and cache_dir.
    std::fs::create_dir_all(e.data.join("crashes")).unwrap();
    std::fs::write(e.data.join("crashes/report.txt"), b"boom").unwrap();
    std::fs::write(e.data.join("parla.log"), b"line\n").unwrap();
    std::fs::write(e.data.join("parla.log.1"), b"old\n").unwrap();
    std::fs::write(e.data.join("state.json"), b"{}").unwrap();
    std::fs::write(e.data.join("updates.json"), b"{}").unwrap();
    std::fs::write(e.data.join("windows.json"), b"{}").unwrap();
    std::fs::write(e.data.join("development_credentials.json"), b"{}").unwrap();
    e.sqlite.open_app().await.unwrap();
    assert!(e.sqlite.app_path().exists());

    std::fs::create_dir_all(e.cache.join("media/fake/w1")).unwrap();
    std::fs::write(e.cache.join("media/fake/w1/a.bin"), b"x").unwrap();
    std::fs::create_dir_all(e.cache.join("call-window/website-data")).unwrap();
    std::fs::write(e.cache.join("call-window/website-data/blob"), b"x").unwrap();

    for id in ["w1", "w2", "w3"] {
        assert!(e.keys.contains(&DbId::Workspace(key(id))));
    }
    assert!(e.keys.contains(&DbId::App));

    // An AI server key in the app's secrets.
    let keychain = std::sync::Arc::new(parla::secret_store::MemoryKeychain::new());
    let secrets = parla::secret_store::AppSecrets::new(keychain.clone());
    secrets
        .set("ai/localhost:8080", domain::SecretText::new("sk-test"))
        .await
        .unwrap();
    cx.update(|cx| cx.set_global(secrets));

    let task = w.update(cx, |w, cx| w.delete_all(cx));
    task.await.unwrap();

    assert!(!e.data.exists(), "data dir gone");
    assert!(!e.cache.exists(), "cache dir gone");
    assert!(e.config.join("settings.json").exists(), "config stays");
    assert!(e.keys.is_empty(), "no keychain item remains");
    assert!(keychain.urls().is_empty(), "no AI key remains");
    assert!(e.registry.accounts().is_empty());
    w.read_with(cx, |w, _| {
        assert_eq!(w.sessions().count(), 0);
        assert_eq!(w.active(), None);
    });
}

/// The semantic index lives in each workspace's database, so it goes too.
#[gpui::test]
async fn delete_all_takes_the_semantic_index(cx: &mut TestAppContext) {
    use store::{Store as _, VectorIndex as _, VectorScope};
    let e = env(cx, "{}");
    let w = workspaces(cx, &e);
    let ws = key("w1");
    e.sqlite
        .apply(
            &ws,
            domain::PersistOp::Messages {
                conversation: domain::test_support::cid("C1"),
                messages: vec![domain::test_support::msg("C1", "1.000000", "hello")],
            },
        )
        .await
        .unwrap();
    let scope = VectorScope::new("m");
    let pending = e.sqlite.vectors_pending(&ws, &scope, 10).await.unwrap();
    e.sqlite
        .vectors_put(&ws, &scope, vec![(pending[0].id.clone(), vec![1.0, 2.0])])
        .await
        .unwrap();
    assert_eq!(
        e.sqlite.vectors_stats(&ws, &scope).await.unwrap().indexed,
        1
    );
    let file = e.sqlite.path(&ws);

    let task = w.update(cx, |w, cx| w.delete_all(cx));
    task.await.unwrap();

    assert!(!file.exists(), "the index went with the workspace store");
}

#[gpui::test]
async fn delete_all_removes_every_plugin_secret(cx: &mut TestAppContext) {
    // `klipy` is installed; `giphy` only has an entry in settings.json.
    let e = env(cx, r#"{"plugins":{"giphy":{"enabled":true}}}"#);
    std::fs::create_dir_all(e.config.join("plugins").join("klipy")).unwrap();
    let w = workspaces(cx, &e);
    let secrets = std::sync::Arc::new(parla::plugins::secrets::MemorySecrets::new());
    secrets.insert("klipy", "api_key", "k-secret");
    secrets.insert("giphy", "api_key", "g-secret");
    let global = secrets.clone();
    cx.update(|cx| cx.set_global(parla::plugins::PluginSecretsHandle(global)));

    let task = w.update(cx, |w, cx| w.delete_all(cx));
    task.await.unwrap();

    assert_eq!(secrets.value("klipy", "api_key"), None);
    assert_eq!(secrets.value("giphy", "api_key"), None);
    assert!(
        !format!("{secrets:?}").contains("api_key"),
        "no plugin secret remains"
    );
}
