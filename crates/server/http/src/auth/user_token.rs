//! What a user token (an app acting for a member, protocol 9.13a) may call.
//! An allow-list: anything not named here, administration included, is
//! refused whatever the member could do, and a call needs the user scope it
//! belongs to and the workspace the token was granted in.

use axum::http::Method;

/// The user scope a request needs: `Some("")` for the identity call every
/// grant may make, `None` for a call a user token may not make at all.
pub fn needed(method: &Method, path: &str) -> Option<&'static str> {
    let rest = path.find("/v1/").map_or(path, |i| &path[i + 4..]);
    let seg: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    match (method.as_str(), seg.as_slice()) {
        ("GET", ["session"]) => Some(""),
        ("PUT", ["me", "status"]) => Some("status_write"),
        (
            "GET",
            [
                "workspaces",
                _,
                "search",
                "messages" | "files" | "conversations",
            ],
        ) => Some("search_read"),
        ("POST", ["workspaces", _, "conversations", _, "messages"]) => Some("post_as_user"),
        ("GET", ["workspaces", _, "conversations"]) => Some("conversations_read"),
        _ => None,
    }
}

/// The workspace in a request path, when it has one.
fn workspace_of(path: &str) -> Option<&str> {
    let rest = path.find("/v1/").map_or(path, |i| &path[i + 4..]);
    let mut it = rest.split('/').filter(|s| !s.is_empty());
    (it.next() == Some("workspaces"))
        .then(|| it.next())
        .flatten()
}

/// `Ok` when a token with `scope` (`chat ws:<id> <user scopes>`) may make the
/// request; otherwise the scope it lacks (`""` when no scope would do).
pub fn check(method: &Method, path: &str, scope: &str) -> Result<(), &'static str> {
    let Some(need) = needed(method, path) else {
        return Err("");
    };
    let has = |s: &str| scope.split_whitespace().any(|x| x == s);
    if let Some(w) = workspace_of(path)
        && !has(&format!("ws:{w}"))
    {
        return Err("");
    }
    if !need.is_empty() && !has(need) {
        return Err(need);
    }
    Ok(())
}
