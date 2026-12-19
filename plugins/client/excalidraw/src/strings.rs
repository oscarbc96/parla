//! Every string the user can see. The text lives in the plugin catalog
//! (`i18n/*.ftl`) and is read through [`t`].

/// A string of the plugin's catalog in the app's language. A key the host
/// does not know comes back as the key itself.
pub fn t(key: &str) -> String {
    parla_client_plugin_sdk::host::t(key, &[]).unwrap_or_else(|_| key.to_string())
}
