//! Provider errors as localized text, shared by every app (core `i18n`
//! catalog). No UI toolkit here.

use crate::ProviderError;
use i18n::LocalizedText;

/// The message for `e`: the provider's own text when it brought one, else the
/// core catalog's wording for the neutral variants.
pub fn provider_error(e: &ProviderError) -> LocalizedText {
    match e {
        ProviderError::Localized(t) => t.clone(),
        ProviderError::SessionExpired => {
            LocalizedText::new("i18n", "provider-error-session-expired")
        }
        ProviderError::RateLimited => LocalizedText::new("i18n", "provider-error-rate-limited"),
        ProviderError::NotAllowed(d) => {
            LocalizedText::new("i18n", "provider-error-not-allowed").with("detail", d.as_str())
        }
        ProviderError::Network(d) => {
            LocalizedText::new("i18n", "provider-error-network").with("detail", d.as_str())
        }
        ProviderError::Unsupported => LocalizedText::new("i18n", "provider-error-unsupported"),
        ProviderError::TooLarge => LocalizedText::new("i18n", "provider-error-too-large"),
        ProviderError::Other(d) => {
            LocalizedText::new("i18n", "provider-error-detail").with("detail", d.as_str())
        }
    }
}

/// The message of a bootstrap that did not answer within
/// [`BOOTSTRAP_TIMEOUT`](crate::first_sync::BOOTSTRAP_TIMEOUT).
pub fn bootstrap_timeout() -> LocalizedText {
    LocalizedText::new("i18n", "provider-error-bootstrap-timeout")
}
