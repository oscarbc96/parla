use std::sync::Arc;

use native::{MemorySecrets, SecretStore as _};
use native_web::{KeyValue, MemoryKeyValue, WebAccount, WebAccounts, WebSecrets};
use settings::WorkspaceKey;

fn account(ws: &str, name: &str) -> WebAccount {
    WebAccount {
        workspace: ws.into(),
        name: name.into(),
        address: "chat.example.org".into(),
        user_id: "u1".into(),
        revocation_endpoint: None,
        client_id: None,
    }
}

#[tokio::test]
async fn secrets_keep_load_and_forget() {
    let kv = Arc::new(MemoryKeyValue::default());
    let s = WebSecrets::new(kv.clone());
    let key = WorkspaceKey::new("native", "w1");
    assert!(s.load(&key).await.unwrap().is_none());
    let saved = native::encode_tokens(&native::auth::Tokens {
        access: "a".repeat(32),
        refresh: Some("r".repeat(32)),
        expires_in: None,
        device_id: None,
        user_id: None,
    });
    s.save(&key, &saved).await.unwrap();
    assert_eq!(&s.load(&key).await.unwrap().unwrap()[..], &saved[..]);
    // Another workspace is another entry.
    assert!(
        s.load(&WorkspaceKey::new("native", "w2"))
            .await
            .unwrap()
            .is_none()
    );
    s.delete(&key).await.unwrap();
    assert!(s.load(&key).await.unwrap().is_none());
    // The same behaviour as the in-memory store the desktop tests use.
    let m = MemorySecrets::default();
    m.save(&key, &saved).await.unwrap();
    assert!(m.load(&key).await.unwrap().is_some());
}

#[tokio::test]
async fn a_secret_that_is_not_text_is_refused() {
    let s = WebSecrets::new(Arc::new(MemoryKeyValue::default()));
    let key = WorkspaceKey::new("native", "w1");
    assert!(s.save(&key, &[0xff, 0xfe]).await.is_err());
}

#[test]
fn accounts_upsert_and_remove() {
    let a = WebAccounts::new(Arc::new(MemoryKeyValue::default()));
    assert!(a.list().is_empty());
    a.upsert(account("w1", "Acme")).unwrap();
    a.upsert(account("w2", "Other")).unwrap();
    a.upsert(account("w1", "Acme 2")).unwrap();
    let names: Vec<_> = a.list().into_iter().map(|x| x.name).collect();
    assert_eq!(names, ["Acme 2", "Other"]);
    a.remove("w1").unwrap();
    assert_eq!(a.list().len(), 1);
}

#[test]
fn an_unreadable_list_is_an_empty_one() {
    let kv = Arc::new(MemoryKeyValue::default());
    kv.set("parla.native.accounts", "{nope").unwrap();
    assert!(WebAccounts::new(kv).list().is_empty());
}

#[tokio::test]
async fn the_access_token_never_reaches_the_tab_storage() {
    let kv = Arc::new(MemoryKeyValue::default());
    let s = WebSecrets::new(kv.clone());
    let key = WorkspaceKey::new("native", "w1");
    let tokens = native::auth::Tokens {
        access: "ACCESS-SECRET-0123456789abcdef".into(),
        refresh: Some("REFRESH-SECRET-0123456789abcdef".into()),
        expires_in: None,
        device_id: None,
        user_id: None,
    };
    s.save(&key, &native::encode_tokens(&tokens)).await.unwrap();

    // Stored: the refresh token only.
    let raw = kv.get("parla.native.secret.native.w1").unwrap();
    assert!(!raw.contains("ACCESS-SECRET"), "{raw}");
    assert!(raw.contains("REFRESH-SECRET"));

    // This page keeps the access token in memory.
    let (a, r) = native::decode_tokens(&s.load(&key).await.unwrap().unwrap()).unwrap();
    assert_eq!(
        (a.as_str(), r.as_deref().map(String::as_str)),
        (
            "ACCESS-SECRET-0123456789abcdef",
            Some("REFRESH-SECRET-0123456789abcdef")
        )
    );

    // A reloaded page has only the refresh token: it renews on first use.
    let reloaded = WebSecrets::new(kv);
    let (a, r) = native::decode_tokens(&reloaded.load(&key).await.unwrap().unwrap()).unwrap();
    assert_eq!(a.as_str(), "");
    assert!(r.is_some());
}
