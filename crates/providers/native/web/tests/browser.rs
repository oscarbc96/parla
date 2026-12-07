//! The real `sessionStorage` behind `WebSecrets` and `WebAccounts`, in a
//! browser (`mise run web:test-browser`). Fixture values only.

use std::sync::Arc;

use native::SecretStore as _;
use native_web::{KeyValue, SessionStorage, WebAccount, WebAccounts, WebSecrets};
use settings::WorkspaceKey;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

fn session() -> web_sys::Storage {
    web_sys::window()
        .expect("a window")
        .session_storage()
        .expect("sessionStorage allowed")
        .expect("sessionStorage present")
}

fn tokens() -> zeroize::Zeroizing<Vec<u8>> {
    native::encode_tokens(&native::auth::Tokens {
        access: "a".repeat(32),
        refresh: Some("r".repeat(32)),
        expires_in: None,
        device_id: None,
        user_id: None,
    })
}

fn secrets() -> WebSecrets {
    WebSecrets::new(Arc::new(SessionStorage))
}

#[wasm_bindgen_test]
fn a_value_round_trips_through_session_storage() {
    SessionStorage.set("parla.test.value", "fixture").unwrap();
    assert_eq!(
        session().get_item("parla.test.value").unwrap().as_deref(),
        Some("fixture")
    );
    SessionStorage.remove("parla.test.value");
    assert_eq!(SessionStorage.get("parla.test.value"), None);
}

#[wasm_bindgen_test]
async fn a_saved_secret_is_stored_in_the_tab_without_its_access_token() {
    let key = WorkspaceKey::new("native", "w-round-trip");
    let saved = tokens();
    secrets().save(&key, &saved).await.unwrap();
    let stored = session()
        .get_item("parla.native.secret.native.w-round-trip")
        .unwrap()
        .expect("the tab keeps the refresh token");
    assert!(stored.contains(&"r".repeat(32)));
    assert!(
        !stored.contains(&"a".repeat(32)),
        "the access token stays in memory"
    );
    // A new value over the same tab (a reload) gets the stored form back.
    let reloaded = secrets().load(&key).await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&reloaded).contains(&"r".repeat(32)));
    secrets().delete(&key).await.unwrap();
}

#[wasm_bindgen_test]
async fn deleting_the_secret_and_the_account_clears_the_tab() {
    let key = WorkspaceKey::new("native", "w-sign-out");
    let storage_key = "parla.native.secret.native.w-sign-out";
    let s = secrets();
    s.save(&key, &tokens()).await.unwrap();
    let accounts = WebAccounts::new(Arc::new(SessionStorage));
    accounts
        .upsert(WebAccount {
            workspace: "w-sign-out".into(),
            name: "Acme".into(),
            address: "chat.example.org".into(),
            user_id: "u1".into(),
            revocation_endpoint: None,
            client_id: None,
        })
        .unwrap();
    assert!(session().get_item(storage_key).unwrap().is_some());
    assert_eq!(accounts.list().len(), 1);

    s.delete(&key).await.unwrap();
    accounts.remove("w-sign-out").unwrap();

    assert!(session().get_item(storage_key).unwrap().is_none());
    assert!(s.load(&key).await.unwrap().is_none());
    assert!(accounts.list().is_empty());
}
