use settings::WorkspaceKey;
use slack_api::{SessionCookie, XoxcToken};
use slack_auth::*;
use url::Url;

fn creds(id: &str) -> WorkspaceCredentials {
    WorkspaceCredentials {
        workspace: WorkspaceKey::new("slack", id),
        user_id: "U0000001".to_string(),
        url: Url::parse("https://example.slack.com/").unwrap(),
        token: XoxcToken::parse("xoxc-0000000001-0000000002-0000000003-aaaa").unwrap(),
        cookie: SessionCookie::parse("d=xoxd-synthetic%2Fcookie; d-s=1700000000").unwrap(),
    }
}

#[tokio::test]
async fn memory_store_round_trip() {
    let store = MemoryStore::default();
    let c = creds("T0000001");
    store.save(&c).await.unwrap();
    let got = store.load(&c.workspace).await.unwrap().unwrap();
    assert_eq!(got.workspace, c.workspace);
    assert_eq!(got.user_id, c.user_id);
    assert_eq!(got.url, c.url);
    assert_eq!(got.token.expose(), c.token.expose());
    assert_eq!(got.cookie.header_value(), c.cookie.header_value());
    store.delete(&c.workspace).await.unwrap();
    assert!(store.load(&c.workspace).await.unwrap().is_none());
}

#[tokio::test]
async fn memory_store_is_per_workspace() {
    let store = MemoryStore::default();
    store.save(&creds("T0000001")).await.unwrap();
    assert!(
        store
            .load(&WorkspaceKey::new("slack", "T0000002"))
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn entry_url_is_per_team() {
    assert_eq!(
        entry_url(&WorkspaceKey::new("slack", "T0000001")),
        "parla://account/slack/T0000001"
    );
}

#[test]
fn codec_round_trips_and_rejects_garbage() {
    let c = creds("T0000001");
    let bytes = encode_credentials(&c);
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains("\"v\":1"));
    let back = decode_credentials(&c.workspace, &c.user_id, &bytes).unwrap();
    assert_eq!(back.token.expose(), c.token.expose());
    assert!(decode_credentials(&c.workspace, "U1", b"not json").is_err());
    assert!(decode_credentials(&c.workspace, "U1", br#"{"v":2}"#).is_err());
}

#[test]
fn stored_url_off_slack_is_rejected() {
    for bad in [
        "http://example.slack.com/",
        "https://evil.example/",
        "https://slack.com.evil.example/",
        "https://user:pw@example.slack.com/",
        "https://example.slack.com:8443/",
    ] {
        let mut c = creds("T0000001");
        c.url = Url::parse(bad).unwrap();
        let bytes = encode_credentials(&c);
        assert!(
            decode_credentials(&c.workspace, &c.user_id, &bytes).is_err(),
            "{bad}"
        );
    }
}

#[derive(Default)]
struct FakeKeychain(std::sync::Mutex<std::collections::HashMap<String, (String, Vec<u8>)>>);

impl sign_in::Keychain for FakeKeychain {
    async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, sign_in::KeychainError> {
        Ok(self.0.lock().unwrap().get(url).cloned())
    }
    async fn write(
        &self,
        url: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), sign_in::KeychainError> {
        self.0
            .lock()
            .unwrap()
            .insert(url.to_string(), (account.to_string(), secret.to_vec()));
        Ok(())
    }
    async fn delete(&self, url: &str) -> Result<(), sign_in::KeychainError> {
        self.0.lock().unwrap().remove(url);
        Ok(())
    }
}

#[tokio::test]
async fn keychain_store_round_trip_through_the_neutral_keychain() {
    let store = KeychainStore::new(FakeKeychain::default());
    let c = creds("T0000002");
    assert!(store.load(&c.workspace).await.unwrap().is_none());
    store.save(&c).await.unwrap();
    let got = store.load(&c.workspace).await.unwrap().unwrap();
    assert_eq!(got.user_id, c.user_id);
    assert_eq!(got.token.expose(), c.token.expose());
    assert_eq!(got.cookie.header_value(), c.cookie.header_value());
    store.delete(&c.workspace).await.unwrap();
    assert!(store.load(&c.workspace).await.unwrap().is_none());
}

#[test]
fn a_payload_that_can_never_be_used_is_damaged() {
    let ws = WorkspaceKey::new("slack", "T0000001");
    let url = "https://example.slack.com/";
    for bad in [
        "not json, xoxc-leak".to_string(),
        r#"{"v":1}"#.to_string(),
        format!(r#"{{"v":1,"token":"leak","cookie":"xoxd-leak","url":"{url}"}}"#),
        format!(r#"{{"v":1,"token":"xoxc-leak","cookie":"leak","url":"{url}"}}"#),
        r#"{"v":1,"token":"xoxc-leak","cookie":"xoxd-leak","url":"https://evil.example/"}"#
            .to_string(),
    ] {
        let err = decode_credentials(&ws, "U1", bad.as_bytes()).unwrap_err();
        assert!(matches!(err, AuthError::Damaged), "{err:?}");
        assert!(!format!("{err} {err:?}").contains("leak"));
    }
}

/// A newer Parla may still read it, so an older one never treats it as broken.
#[test]
fn a_payload_of_another_version_is_not_damaged() {
    let ws = WorkspaceKey::new("slack", "T0000001");
    for other in [
        r#"{"v":2}"#,
        r#"{"v":2,"token":"xoxc-a","cookie":"xoxd-a","url":"https://example.slack.com/"}"#,
    ] {
        let err = decode_credentials(&ws, "U1", other.as_bytes()).unwrap_err();
        assert!(matches!(err, AuthError::Keychain(_)), "{err:?}");
    }
}

/// Every read fails with this error.
struct FailingKeychain(sign_in::KeychainError);

impl sign_in::Keychain for FailingKeychain {
    async fn read(&self, _: &str) -> Result<Option<(String, Vec<u8>)>, sign_in::KeychainError> {
        Err(self.0.clone())
    }
    async fn write(&self, _: &str, _: &str, _: &[u8]) -> Result<(), sign_in::KeychainError> {
        Err(self.0.clone())
    }
    async fn delete(&self, _: &str) -> Result<(), sign_in::KeychainError> {
        Err(self.0.clone())
    }
}

#[tokio::test]
async fn keychain_store_keeps_damaged_apart_from_other_failures() {
    use sign_in::KeychainError;
    let ws = WorkspaceKey::new("slack", "T0000001");
    let store = KeychainStore::new(FailingKeychain(KeychainError::Damaged));
    let err = store.load(&ws).await.unwrap_err();
    assert!(matches!(err, AuthError::Damaged), "{err:?}");
    let store = KeychainStore::new(FailingKeychain(KeychainError::Failed("locked".into())));
    let err = store.load(&ws).await.unwrap_err();
    assert!(matches!(err, AuthError::Keychain(_)), "{err:?}");
}
