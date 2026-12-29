use slack_api::{ApiError, CredentialError};

/// Auth failures. `Display` never includes a secret.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("no workspaces with a session token were found")]
    NoTeams,
    #[error("the local configuration could not be read")]
    BadConfig,
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("keychain error: {0}")]
    Keychain(String),
    /// The stored sign-in was read, or its store is sure, and it can never be
    /// used again. A store that is locked or denied is [`Self::Keychain`].
    #[error("the stored sign-in is damaged")]
    Damaged,
    #[error("the session has expired")]
    Expired,
    #[error("webview error: {0}")]
    Webview(String),
}
