//! The OAuth redirect: the server sends the browser back to `<base>callback/`
//! with the answer in the query. The boot script moves the query out of the
//! address bar and the app reads it here.

use url::form_urlencoded;

/// Whether `path` is the OAuth redirect address under `base_path` (where the
/// server serves the app, from its `parla-base` meta: `/app/`, or
/// `/parla/app/` behind a prefix).
pub fn is_callback_path(base_path: &str, path: &str) -> bool {
    let callback = format!("{base_path}callback/");
    path == callback || path == callback.trim_end_matches('/')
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
    /// The address the browser was sent to: `origin` and the callback path
    /// with this answer as the query (what `native_web` completes a sign-in with).
    pub fn to_url(&self, origin: &str) -> String {
        let mut q = form_urlencoded::Serializer::new(String::new());
        match self {
            Self::Code {
                code,
                state,
                issuer,
            } => {
                q.append_pair("code", code).append_pair("state", state);
                if let Some(i) = issuer {
                    q.append_pair("iss", i);
                }
            }
            Self::Denied {
                error,
                description,
                state,
            } => {
                q.append_pair("error", error);
                if let Some(d) = description {
                    q.append_pair("error_description", d);
                }
                if let Some(s) = state {
                    q.append_pair("state", s);
                }
            }
        }
        format!(
            "{}{CALLBACK_PATH}?{}",
            origin.trim_end_matches('/'),
            q.finish()
        )
    }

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
