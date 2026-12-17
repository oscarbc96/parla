//! Every string the user can see. The text lives in the plugin catalog
//! (`i18n/*.ftl`) and is read through [`t`] and [`ta`]. Plurals pick a
//! `-one` or `-other` key in code because plugin arguments reach the host as
//! text, which a Fluent selector cannot match by plural category.

/// Atlassian's page where a user creates an API token.
pub const API_TOKEN_URL: &str = "https://id.atlassian.com/manage-profile/security/api-tokens";

pub fn comments(n: u64) -> String {
    let key = if n == 1 {
        "n-comments-one"
    } else {
        "n-comments-other"
    };
    ta(key, &[("n", &n.to_string())])
}

/// The note above the comments when some are not drawn.
pub fn earlier_comments(n: u64) -> String {
    let key = if n == 1 {
        "earlier-comments-one"
    } else {
        "earlier-comments-other"
    };
    ta(key, &[("n", &n.to_string())])
}

/// A string of the plugin's catalog in the app's language. A key the host
/// does not know comes back as the key itself.
pub fn t(key: &str) -> String {
    ta(key, &[])
}

/// [`t`] with `{ $name }` placeholders filled.
pub fn ta(key: &str, args: &[(&str, &str)]) -> String {
    parla_client_plugin_sdk::host::t(key, args).unwrap_or_else(|_| key.to_string())
}
