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
    identity_of(&WebSecrets::new(kv.clone()), ws)
}

fn identity_of(secrets: &WebSecrets, ws: &WorkspaceKey) -> IdentityStore {
    let keys: Arc<dyn native::SecretStore> = Arc::new(secrets.call_keys());
    IdentityStore {
        secrets: Some((keys, call_key_entry(ws))),
    }
}

/// A store whose writes can be made to fail.
#[derive(Default)]
struct FlakyKv {
    inner: MemoryKeyValue,
    broken: std::sync::atomic::AtomicBool,
}

impl KeyValue for FlakyKv {
    fn get(&self, key: &str) -> Option<String> {
        self.inner.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("storage is full".into());
        }
        self.inner.set(key, value)
    }
    fn remove(&self, key: &str) {
        self.inner.remove(key)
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
            .call_keys()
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
    let kept = secrets
        .call_keys()
        .load(&call_key_entry(&ws))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8(kept.to_vec()).unwrap();
    let b64 = text
        .split("\"seed\":\"")
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .to_owned();
    assert!(!b64.is_empty());
    for dump in [format!("{secrets:?}"), format!("{:?}", secrets.call_keys())] {
        assert!(!dump.contains(&b64), "{dump}");
        assert!(!dump.contains(&format!("{:?}", &*seed)), "{dump}");
    }
}

#[tokio::test]
async fn a_workspace_id_ending_like_a_call_key_entry_aliases_nothing() {
    let kv = Arc::new(MemoryKeyValue::default());
    let (w1, odd) = (
        WorkspaceKey::new("native", "w1"),
        WorkspaceKey::new("native", "w1#call-identity"),
    );
    let secrets = WebSecrets::new(kv.clone());
    let seed = identity_of(&secrets, &w1)
        .load_or_create("d1")
        .await
        .unwrap();
    // The odd workspace keeps and loses its tokens as any other.
    let saved = tokens();
    secrets.save(&odd, &saved).await.unwrap();
    assert_eq!(&secrets.load(&odd).await.unwrap().unwrap()[..], &saved[..]);
    assert!(native::decode_tokens(&secrets.load(&odd).await.unwrap().unwrap()).is_ok());
    secrets.delete(&odd).await.unwrap();
    // The seed of the other workspace is untouched.
    let again = identity_of(&secrets, &w1)
        .load_or_create("d1")
        .await
        .unwrap();
    assert_eq!(*seed, *again);
    // And the odd workspace's tokens do not hide behind w1's seed.
    secrets.save(&w1, &saved).await.unwrap();
    secrets.save(&odd, &saved).await.unwrap();
    secrets.delete(&w1).await.unwrap();
    assert!(secrets.load(&odd).await.unwrap().is_some());
}

#[tokio::test]
async fn no_seed_is_made_after_a_wipe_until_the_next_sign_in() {
    let kv = Arc::new(MemoryKeyValue::default());
    let ws = WorkspaceKey::new("native", "w1");
    let secrets = WebSecrets::new(kv.clone());
    secrets.save(&ws, &tokens()).await.unwrap();
    secrets.delete(&ws).await.unwrap();
    // A join in flight asks for the key after the wipe: refused, nothing kept.
    assert!(
        identity_of(&secrets, &ws)
            .load_or_create("d1")
            .await
            .is_err()
    );
    // A token refresh save is not a sign-in: still refused.
    secrets.save(&ws, &tokens()).await.unwrap();
    assert!(
        identity_of(&secrets, &ws)
            .load_or_create("d1")
            .await
            .is_err()
    );
    assert!(
        secrets
            .call_keys()
            .load(&call_key_entry(&ws))
            .await
            .unwrap()
            .is_none()
    );
    // The next sign-in lets a seed be kept again.
    secrets.save_signed_in(&ws, &tokens()).await.unwrap();
    let a = identity_of(&secrets, &ws)
        .load_or_create("d1")
        .await
        .unwrap();
    let b = identity_of(&secrets, &ws)
        .load_or_create("d1")
        .await
        .unwrap();
    assert_eq!(*a, *b);
}

#[tokio::test]
async fn a_store_that_cannot_write_keeps_one_key_for_the_session() {
    let kv = Arc::new(FlakyKv::default());
    kv.broken.store(true, std::sync::atomic::Ordering::SeqCst);
    let ws = WorkspaceKey::new("native", "w1");
    let secrets = WebSecrets::new(kv.clone());
    let first = identity_of(&secrets, &ws)
        .load_or_create("d1")
        .await
        .unwrap();
    let again = identity_of(&secrets, &ws)
        .load_or_create("d1")
        .await
        .unwrap();
    assert_eq!(*first, *again, "the same key for the whole session");
    assert!(
        kv.get("parla.native.callkey.native.w1#call-identity")
            .is_none()
    );
    // A sign-out forgets it.
    secrets.delete(&ws).await.unwrap();
    assert!(
        secrets
            .call_keys()
            .load(&call_key_entry(&ws))
            .await
            .unwrap()
            .is_none()
    );
}
