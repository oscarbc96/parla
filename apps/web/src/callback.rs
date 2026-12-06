//! The OAuth redirect: the server sends the browser back to `/app/callback/`
//! with the answer in the query. The boot script moves the query out of the
//! address bar and the app reads it here.

use url::form_urlencoded;

/// Where the authorization server redirects to, under the app's own origin.
pub const CALLBACK_PATH: &str = "/app/callback/";

/// Whether `path` is the OAuth redirect address.
pub fn is_callback_path(path: &str) -> bool {
    path == CALLBACK_PATH || path == CALLBACK_PATH.trim_end_matches('/')
}

/// What came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    Code {
        code: String,
        state: String,
        issuer: Option<String>,
    },
    Denied {
        error: String,
        description: Option<String>,
        state: Option<String>,
    },
}

impl Callback {
    /// The answer in `query` (with or without the leading `?`); `None` when it
    /// is not an authorization answer (a code needs its `state`).
    pub fn parse(query: &str) -> Option<Self> {
        let query = query.strip_prefix('?').unwrap_or(query);
        let (mut code, mut state, mut issuer, mut error, mut description) =
            (None, None, None, None, None);
        for (k, v) in form_urlencoded::parse(query.as_bytes()) {
            let slot = match &*k {
                "code" => &mut code,
                "state" => &mut state,
                "iss" => &mut issuer,
                "error" => &mut error,
                "error_description" => &mut description,
                _ => continue,
            };
            slot.get_or_insert(v.into_owned());
        }
        if let Some(error) = error {
            return Some(Self::Denied {
                error,
                description,
                state,
            });
        }
        Some(Self::Code {
            code: code?,
            state: state?,
            issuer,
        })
    }
}
