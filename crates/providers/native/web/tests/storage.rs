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
    }
}

#[tokio::test]
async fn secrets_keep_load_and_forget() {
    let kv = Arc::new(MemoryKeyValue::default());
    let s = WebSecrets::new(kv.clone());
    let key = WorkspaceKey::new("native", "w1");
    assert!(s.load(&key).await.unwrap().is_none());
    s.save(&key, br#"{"access":"a"}"#).await.unwrap();
    assert_eq!(
        &s.load(&key).await.unwrap().unwrap()[..],
        br#"{"access":"a"}"#
    );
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
    m.save(&key, b"x").await.unwrap();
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
