//! A rendered preview of an HTML file someone sent: untrusted content in a
//! view that shows it and lets it do nothing else.
//!
//! The rules here are pure and build everywhere; the view ([`HtmlPreview`])
//! is macOS only. The layers overlap, so that one slip does not open the page;
//! `tests/preview_probe` runs a hostile page against all of them together:
//!
//! - Page scripts are off (WebKit's content JavaScript switch, and the policy
//!   header). WebKit has no public way to turn off WebRTC, which neither a
//!   content policy nor content rules govern, so a page with scripts could
//!   still reach the network.
//! - The policy header ([`response_headers`]) starts from nothing: inline
//!   styles and `data:` images and fonts only, in an opaque origin. No media:
//!   a `data:` playlist can name remote parts, fetched outside the page.
//! - Content rules ([`CONTENT_RULES`]) block every other URL, preconnects
//!   and name lookups included. The page does not load until they are in
//!   place, and a WebKit that does not ask them about lookups shows no
//!   preview ([`rules_cover_lookups`]).
//! - Navigation ([`decide`]) stays on the document. A click on a web link is
//!   handed to the browser; nothing else leaves. WebKit's link preconnect is
//!   off, so the click itself connects to nothing.
//! - The document is served from memory under a scheme of its own
//!   ([`serves`]), into a store that is dropped with the view, with no
//!   script bridge, no injected script, no file panel and no context menu.
//!
//! The reader can ask for the remote images, style sheets and fonts of one
//! file ([`RemoteContent::Allowed`]). Only the policy header and the content
//! rules change, and only for those three; every other layer stays as it is.

use url::Url;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{HtmlPreview, PreviewError, compile_rules_for_tests};

/// The scheme the document is served under; no other view knows it.
pub const SCHEME: &str = "parla-preview";

/// The one URL that loads.
pub const DOCUMENT_URL: &str = "parla-preview://document/";

/// Whether the page may load pictures, style sheets and fonts from the web.
/// Loading them tells their server the reader's address and that the file was
/// opened, so nothing but the reader's own request allows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RemoteContent {
    #[default]
    Blocked,
    /// `http` and `https` images, style sheets and fonts; nothing else.
    Allowed,
}

/// WebKit content rules: block every URL, except the document and `data:`.
pub const CONTENT_RULES: &str = r#"[
{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
{"trigger":{"url-filter":"^parla-preview://document/$"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}}
]"#;

/// [`CONTENT_RULES`], and web images, style sheets and fonts.
const CONTENT_RULES_REMOTE: &str = r#"[
{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
{"trigger":{"url-filter":"^parla-preview://document/$"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}},
{"trigger":{"url-filter":"^https?://","resource-type":["image","style-sheet","font"]},"action":{"type":"ignore-previous-rules"}}
]"#;

/// The rules a page is shown under, and what the name WebKit compiles them by
/// starts with. Each list has its own: WebKit compiles through a file of that
/// name.
pub const fn content_rules(remote: RemoteContent) -> (&'static str, &'static str) {
    match remote {
        RemoteContent::Blocked => (SCHEME, CONTENT_RULES),
        RemoteContent::Allowed => ("parla-preview-remote", CONTENT_RULES_REMOTE),
    }
}

const POLICY: &str = "default-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; \
     child-src 'none'; worker-src 'none'; object-src 'none'; manifest-src 'none'; \
     style-src 'unsafe-inline' data:; img-src data:; font-src data:; media-src 'none'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'none'; sandbox allow-popups";

/// [`POLICY`] with web sources for styles, images and fonts.
const POLICY_REMOTE: &str = "default-src 'none'; script-src 'none'; connect-src 'none'; frame-src 'none'; \
     child-src 'none'; worker-src 'none'; object-src 'none'; manifest-src 'none'; \
     style-src 'unsafe-inline' data: http: https:; img-src data: http: https:; \
     font-src data: http: https:; media-src 'none'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'none'; sandbox allow-popups";

/// The headers the document is served with. The policy header binds the page
/// before its first byte is parsed, so nothing in the page can loosen it.
/// `allow-popups` lets a click on a `target=_blank` link reach [`decide`]; no
/// window is ever made.
pub const fn response_headers(remote: RemoteContent) -> [(&'static str, &'static str); 6] {
    [
        ("Content-Type", "text/html; charset=utf-8"),
        (
            "Content-Security-Policy",
            match remote {
                RemoteContent::Blocked => POLICY,
                RemoteContent::Allowed => POLICY_REMOTE,
            },
        ),
        ("X-DNS-Prefetch-Control", "off"),
        ("X-Content-Type-Options", "nosniff"),
        ("Referrer-Policy", "no-referrer"),
        ("Cache-Control", "no-store"),
    ]
}

/// Whether this WebKit (its bundle version, such as `20621.1.15`) asks the
/// content rules before it looks up the host of a `dns-prefetch` link. Older
/// ones just look it up, and a name of the sender's choice tells them that the
/// file was opened. The first is 621 (Safari 18.4, macOS 15.4); the digits
/// before it stand for the system.
pub fn rules_cover_lookups(bundle_version: &str) -> bool {
    let build = bundle_version.split('.').next().unwrap_or_default();
    build.len() == 5 && build.parse::<u32>().is_ok_and(|b| b % 1000 >= 621)
}

/// Whether the scheme answers this request: the document, read only.
pub fn serves(method: &str, url: &str) -> bool {
    method == "GET" && url == DOCUMENT_URL
}

/// A navigation the page asks for.
#[derive(Clone, Copy, Debug)]
pub struct Navigation<'a> {
    pub url: &'a str,
    /// In the page itself, not in a frame and not in a new window.
    pub main_frame: bool,
    /// The reader activated a link. Page scripts are off, so no page can
    /// fake it.
    pub clicked: bool,
}

/// What happens to a [`Navigation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Load,
    /// Cancelled here and opened in the reader's browser.
    OpenInBrowser(Url),
    Deny,
}

/// The document (or a place in it) loads, a clicked `http` or `https` link
/// goes to the browser, everything else is denied.
pub fn decide(nav: &Navigation<'_>) -> Verdict {
    let without_fragment = nav.url.split_once('#').map_or(nav.url, |(u, _)| u);
    if nav.main_frame && without_fragment == DOCUMENT_URL {
        return Verdict::Load;
    }
    if !nav.clicked {
        return Verdict::Deny;
    }
    match Url::parse(nav.url) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Verdict::OpenInBrowser(url),
        _ => Verdict::Deny,
    }
}
