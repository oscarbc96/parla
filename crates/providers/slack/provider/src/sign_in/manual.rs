use std::path::Path;

use futures::channel::mpsc::UnboundedSender;
use sign_in::{Candidate, RefreshStep, SignInError};
use slack_api::SessionCookie;
use slack_auth::{AuthError, parse_local_config};

use super::finish::save_reported;
use super::picker::updated;
use crate::factory::CredentialBackend;

fn failed(e: AuthError) -> SignInError {
    SignInError::Failed(super::auth_error_text(&e))
}

/// Verifies and saves what the user pasted: the `d` cookie and the console
/// output (the local config, which holds the token and URL of each workspace).
/// Each saved workspace is reported to `progress`; a save that `progress` no
/// longer takes is undone, like a cancelled window sign-in.
pub async fn complete_manual(
    backend: &dyn CredentialBackend,
    accounts_path: &Path,
    cookie: &str,
    config: &str,
    progress: UnboundedSender<RefreshStep>,
) -> Result<Vec<Candidate>, SignInError> {
    let found = parse_local_config(config.trim()).map_err(failed)?;
    let cookie = SessionCookie::parse(cookie).map_err(|e| failed(e.into()))?;
    save_reported(backend, accounts_path, cookie, found, progress, updated).await
}

#[cfg(test)]
mod tests {
    use slack_auth::MemoryStore;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const OK: &str = r#"{"ok":true,"url":"https://example.invalid/","team":"Example Team","user":"alice","team_id":"T0000001","user_id":"U0000001","is_enterprise_install":false}"#;

    fn config(url: &str) -> String {
        format!(
            r#"{{"teams":{{"T0000001":{{"name":"Example","url":"{url}/","token":"xoxc-1-2-3-aaaa"}}}}}}"#
        )
    }

    #[tokio::test]
    async fn rejects_a_bad_cookie_and_accepts_a_good_one() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/auth.test"))
            .respond_with(ResponseTemplate::new(200).set_body_string(OK))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let accounts = dir.path().join("accounts.json");
        let store = MemoryStore::default();
        let config = config(&server.uri());
        let (progress, _steps) = futures::channel::mpsc::unbounded();

        let err = complete_manual(
            &store,
            &accounts,
            "not-a-cookie-leak",
            &config,
            progress.clone(),
        )
        .await
        .unwrap_err();
        let SignInError::Failed(msg) = err else {
            panic!("expected Failed");
        };
        assert!(!format!("{msg:?}").contains("leak"), "{msg:?}");
        assert!(server.received_requests().await.unwrap().is_empty());

        for cookie in ["xoxd-synthetic", "d=xoxd-synthetic; d-s=1700000000"] {
            let found = complete_manual(&store, &accounts, cookie, &config, progress.clone())
                .await
                .unwrap();
            assert_eq!(found.len(), 1);
            assert!(found[0].ready);
        }
    }
}
