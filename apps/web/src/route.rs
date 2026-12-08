//! The router: the app's place lives in the URL fragment
//! (`/app/#/w/{ws}/c/{conv}`), so the server needs no rewrites.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.');

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Home,
    Workspace {
        ws: String,
    },
    Conversation {
        ws: String,
        conv: String,
    },
    /// A conversation opened at one message (`ts` is the message's id in it).
    Message {
        ws: String,
        conv: String,
        ts: String,
    },
}

fn segment(s: &str) -> Option<String> {
    let s = percent_decode_str(s).decode_utf8().ok()?;
    (!s.is_empty()).then(|| s.into_owned())
}

impl Route {
    /// The route of a fragment (`location.hash`), with or without the `#`.
    /// Anything that is not a route is [`Route::Home`].
    pub fn from_fragment(fragment: &str) -> Self {
        let path = fragment.strip_prefix('#').unwrap_or(fragment);
        let path = path.strip_prefix('/').unwrap_or(path);
        let path = path.strip_suffix('/').unwrap_or(path);
        let parts: Vec<&str> = path.split('/').collect();
        match parts.as_slice() {
            ["w", ws] => segment(ws).map(|ws| Self::Workspace { ws }),
            ["w", ws, "c", conv] => segment(ws)
                .zip(segment(conv))
                .map(|(ws, conv)| Self::Conversation { ws, conv }),
            ["w", ws, "c", conv, "m", ts] => segment(ws)
                .zip(segment(conv))
                .zip(segment(ts))
                .map(|((ws, conv), ts)| Self::Message { ws, conv, ts }),
            _ => None,
        }
        .unwrap_or(Self::Home)
    }

    /// The route a link into this app names: `link` is under `app_url` (the
    /// app's address with its trailing slash) and its fragment is a
    /// conversation or a message. Anything else, another origin or path
    /// included, is `None`.
    pub fn from_app_link(app_url: &str, link: &str) -> Option<Self> {
        let rest = link.strip_prefix(app_url)?;
        let fragment = rest.strip_prefix('#')?;
        match Self::from_fragment(fragment) {
            Self::Home | Self::Workspace { .. } => None,
            route => Some(route),
        }
    }

    /// The fragment that opens this route.
    pub fn to_fragment(&self) -> String {
        let enc = |s: &str| utf8_percent_encode(s, SEGMENT).to_string();
        match self {
            Self::Home => "#/".to_owned(),
            Self::Workspace { ws } => format!("#/w/{}", enc(ws)),
            Self::Conversation { ws, conv } => format!("#/w/{}/c/{}", enc(ws), enc(conv)),
            Self::Message { ws, conv, ts } => {
                format!("#/w/{}/c/{}/m/{}", enc(ws), enc(conv), enc(ts))
            }
        }
    }
}
