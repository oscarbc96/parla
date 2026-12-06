//! The OAuth redirect: the server sends the browser back to `<base>callback/`
//! with the answer in the query. The boot script moves the query out of the
//! address bar and the app reads it here.

use url::form_urlencoded;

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
        /// The issuer the answer says it came from (RFC 9207), checked with
        /// the `state` before a refusal is shown.
        issuer: Option<String>,
    },
}

impl Callback {
    /// The address the browser was sent to: the `callback_url` with this
    /// answer as the query (what `native_web` completes a sign-in with).
    pub fn to_url(&self, callback_url: &str) -> String {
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
                issuer,
            } => {
                q.append_pair("error", error);
                if let Some(d) = description {
                    q.append_pair("error_description", d);
                }
                if let Some(s) = state {
                    q.append_pair("state", s);
                }
                if let Some(i) = issuer {
                    q.append_pair("iss", i);
                }
            }
        }
        format!("{callback_url}?{}", q.finish())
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
                issuer,
            });
        }
        Some(Self::Code {
            code: code?,
            state: state?,
            issuer,
        })
    }
}
