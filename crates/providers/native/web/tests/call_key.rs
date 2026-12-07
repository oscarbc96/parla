use std::sync::Arc;

use native::{IdentityStore, SecretStore as _, call_key_entry};
use native_web::{KeyValue, MemoryKeyValue, WebSecrets};
use settings::WorkspaceKey;

fn tokens() -> zeroize::Zeroizing<Vec<u8>> {
    native::encode_tokens(&native::auth::Tokens {
        access: "a".repeat(32),
        refresh: Some("r".repeat(32)),
        expires_in: None,
        device_id: None,
        user_id: None,
    })
}

fn identity(kv: &Arc<MemoryKeyValue>, ws: &WorkspaceKey) -> IdentityStore {
    let secrets: Arc<dyn native::SecretStore> = Arc::new(WebSecrets::new(kv.clone()));
    IdentityStore {
        secrets: Some((secrets, call_key_entry(ws))),
    }
}

#[tokio::test]
async fn the_call_key_survives_a_reload() {
    let kv = Arc::new(MemoryKeyValue::default());
    let ws = WorkspaceKey::new("native", "w1");
    let first = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    // A reload: new values over the same tab storage.
    let again = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    assert_eq!(*first, *again);
}

#[tokio::test]
async fn sign_out_wipes_the_call_key() {
    let kv = Arc::new(MemoryKeyValue::default());
    let ws = WorkspaceKey::new("native", "w1");
    let secrets = WebSecrets::new(kv.clone());
    secrets.save(&ws, &tokens()).await.unwrap();
    let first = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    // The sign-out deletes the tokens of the workspace.
    secrets.delete(&ws).await.unwrap();
    assert!(
        WebSecrets::new(kv.clone())
            .load(&call_key_entry(&ws))
            .await
            .unwrap()
            .is_none()
    );
    let next = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    assert_ne!(*first, *next);
}

#[tokio::test]
async fn a_new_device_id_gets_a_new_call_key() {
    let kv = Arc::new(MemoryKeyValue::default());
    let ws = WorkspaceKey::new("native", "w1");
    let one = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    let two = identity(&kv, &ws).load_or_create("d2").await.unwrap();
    assert_ne!(*one, *two);
    // The new device's key is the kept one now.
    let again = identity(&kv, &ws).load_or_create("d2").await.unwrap();
    assert_eq!(*two, *again);
}

#[tokio::test]
async fn the_seed_never_appears_in_debug_output() {
    let kv = Arc::new(MemoryKeyValue::default());
    let ws = WorkspaceKey::new("native", "w1");
    let secrets = WebSecrets::new(kv.clone());
    secrets.save(&ws, &tokens()).await.unwrap();
    let seed = identity(&kv, &ws).load_or_create("d1").await.unwrap();
    let kept = secrets.load(&call_key_entry(&ws)).await.unwrap().unwrap();
    let text = String::from_utf8(kept.to_vec()).unwrap();
    let b64 = text
        .split("\"seed\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .to_owned();
    assert!(!b64.is_empty());
    for dump in [format!("{secrets:?}"), format!("{:?}", kv.get("x"))] {
        assert!(!dump.contains(&b64), "{dump}");
        assert!(!dump.contains(&format!("{:?}", &*seed)), "{dump}");
    }
}
