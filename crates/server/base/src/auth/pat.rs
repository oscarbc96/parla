//! Personal access tokens: token ids and the scope helpers. The
//! scope vocabulary and the route table are in [`super::scopes`] (protocol
//! 5.3).

use axum::http::Method;

/// Every token starts with this, so a leaked one is recognisable.
pub const TOKEN_PREFIX: &str = "parla_pat_";
/// Characters of a token shown in lists (the non-secret prefix).
pub const SHOWN_PREFIX: usize = TOKEN_PREFIX.len() + 4;
/// Id prefix of a token and of its principal's device id.
pub const ID_PREFIX: &str = "pat_";

/// The requested scopes, validated, expanded and in a fixed order.
pub fn normalize(requested: &[String]) -> Result<Vec<String>, String> {
    super::scopes::expand(requested)
}

/// The scope string of a token's principal: its scopes plus `chat` when it
/// may change anything (the OAuth vocabulary the handlers check).
pub fn principal_scope(scopes: &[String]) -> String {
    let writes = scopes.iter().any(|s| !super::scopes::is_read_only(s));
    let mut out = scopes.join(" ");
    if writes {
        out.push_str(" chat");
    }
    out
}

/// What a request needs, from its method and path.
pub fn required(method: &Method, path: &str) -> super::scopes::Need {
    super::scopes::need(method, path)
}
