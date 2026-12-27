//! The request checks of the account pages (sign-in, OAuth consent, setup,
//! invitations, reset, sign-up, passkeys and their `/webauthn/*` calls):
//! S 8.6.11, review finding F-6. The guest join page (`/call/*`) shares
//! their origin, so a compromised page bundle could open an account page
//! and drive it with the account cookie. The responses cut that link
//! (`Cross-Origin-Opener-Policy: noopener-allow-popups` on the account
//! pages against `same-origin` on the guest page: the values never match,
//! so the opened page always gets a browsing context group of its own and
//! the opener's handle is closed). This layer adds what the request headers
//! can tell (Fetch Metadata, `Origin`, `Referer`), in that order:
//!
//! 1. A navigation into a frame or an embed (`Sec-Fetch-Mode: navigate`,
//!    `Sec-Fetch-Dest` other than `document`) is refused, as is any
//!    non-navigation request from another site (an `<img>` or `<script>`
//!    pointing at a page).
//! 2. A same-origin navigation is refused when its `Referer` is the guest
//!    page, or when it has neither a user activation (`Sec-Fetch-User: ?1`)
//!    nor a same-origin `Referer`. That is what `window.open()` or a
//!    `location` change from a script of this origin looks like outside a
//!    click, from a page that sends no referrer (the guest page sends
//!    `Referrer-Policy: no-referrer`). The account pages send
//!    `Referrer-Policy: same-origin`, so their own links, form posts,
//!    redirects and script navigations always carry their `Referer` (Safari
//!    sends no `Sec-Fetch-User` at all and still passes on it).
//! 3. A form post or call (any method but `GET` and `HEAD`) is refused when
//!    its `Origin` is another origin than the public URL's, or, with no or a
//!    `null` `Origin`, when `Sec-Fetch-Site` says another site sent it. The
//!    CSRF token stays required on top.
//!
//! Limits: requests without Fetch Metadata (older browsers, native clients)
//! pass rule 2; a script that opens the page inside a user's click carries
//! `Sec-Fetch-User: ?1` (HTML sets the request's user activation from the
//! source's transient activation), and one that rewrites its own address
//! with `history.pushState` and lowers its referrer policy can present an
//! account page as its `Referer`. Rule 2 stops the plain case; the opener
//! policy is what stops the rest, and a separate origin for `/call/*` is the
//! complete fix (S 8.6.11, operations guide).

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

use super::pages::{respond, url_path};
use super::pages_ui as ui;
use crate::state::AppState;

/// The middleware: refuses what the rules above refuse, before the handler.
pub async fn layer(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let (parts, body) = req.into_parts();
    let public = super::resolve_org(&st, &parts)
        .ok()
        .map(|org| st.public_url(&org.org_id));
    if refused(&parts.method, &parts.headers, public.as_deref()) {
        return respond(StatusCode::FORBIDDEN, ui::opened_elsewhere(), None);
    }
    next.run(Request::from_parts(parts, body)).await
}

/// The middleware of the token and revocation endpoints: a request that
/// another site's page made is refused before anything is counted against the
/// visitor's address.
pub async fn token_layer(State(st): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let (parts, body) = req.into_parts();
    if let Ok(org) = super::resolve_org(&st, &parts)
        && sent_by_another_site(&parts.headers, &st.public_url(&org.org_id))
    {
        return super::auth::oauth_error(
            403,
            "invalid_request",
            "This request came from another site.",
        );
    }
    next.run(Request::from_parts(parts, body)).await
}

/// Whether a page of another site made this request. Browsers say so in
/// `Sec-Fetch-Site`, or else in the `Origin` of every post. Native apps and
/// command line clients send neither header and are never refused.
fn sent_by_another_site(h: &HeaderMap, public: &str) -> bool {
    match h.get("sec-fetch-site").map(|v| v.as_bytes()) {
        Some(b"cross-site" | b"same-site") => true,
        Some(_) => false,
        None => h.get("origin").is_some_and(|o| {
            crate::features::origin_of(public).is_none_or(|p| o.as_bytes() != p.as_bytes())
        }),
    }
}

/// Whether a request to an account page is refused; `public` is the
/// organisation's public URL (its origin and path prefix).
fn refused(method: &Method, h: &HeaderMap, public: Option<&str>) -> bool {
    let get = |name: &str| h.get(name).and_then(|v| v.to_str().ok());
    let site = get("sec-fetch-site");
    let navigate = get("sec-fetch-mode") == Some("navigate");
    let other_site = matches!(site, Some("cross-site" | "same-site"));
    let origin = public.and_then(crate::features::origin_of);
    // 1. Frames, embeds, and subresource loads from another site.
    if navigate && get("sec-fetch-dest").is_some_and(|d| d != "document") {
        return true;
    }
    if !navigate && other_site {
        return true;
    }
    // 2. Opened by a script of this origin.
    if navigate && site == Some("same-origin") {
        let referer = get("referer").filter(|r| {
            origin
                .as_deref()
                .is_some_and(|o| crate::features::origin_of(r).as_deref() == Some(o))
        });
        if referer.is_some_and(|r| is_guest_page(&url_path(r), public)) {
            return true;
        }
        if get("sec-fetch-user") != Some("?1") && referer.is_none() {
            return true;
        }
    }
    // 3. Posts from elsewhere.
    if method != Method::GET && method != Method::HEAD {
        match get("origin") {
            Some(o) if o != "null" => return origin.as_deref() != Some(o),
            _ => return other_site,
        }
    }
    false
}

/// Whether a path is the guest page's (`/call/...`), under the public
/// URL's prefix or at the root (a proxy that strips the prefix).
fn is_guest_page(path: &str, public: Option<&str>) -> bool {
    let prefix = public
        .map(url_path)
        .filter(|p| p != "/")
        .unwrap_or_default();
    let under = |p: &str| p == "/call" || p.starts_with("/call/");
    under(path) || path.strip_prefix(prefix.as_str()).is_some_and(under)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        m
    }

    const PUBLIC: Option<&str> = Some("https://chat.example.org/parla");

    #[test]
    fn the_guest_page_is_known_under_the_prefix_and_at_the_root() {
        assert!(is_guest_page("/parla/call/abc", PUBLIC));
        assert!(is_guest_page("/call/abc", PUBLIC));
        assert!(!is_guest_page("/parla/oauth/authorize", PUBLIC));
        assert!(!is_guest_page("/parla/callback", PUBLIC));
    }

    #[test]
    fn a_referrer_from_another_origin_does_not_count() {
        let base = [
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        let mut with = base.to_vec();
        with.push(("referer", "https://chat.example.org/parla/oauth/authorize"));
        assert!(!refused(&Method::GET, &h(&with), PUBLIC));
        let mut other = base.to_vec();
        other.push(("referer", "https://elsewhere.example/parla/oauth/authorize"));
        assert!(refused(&Method::GET, &h(&other), PUBLIC));
        assert!(refused(&Method::GET, &h(&base), PUBLIC));
    }

    #[test]
    fn a_token_request_is_refused_only_from_another_site() {
        let other = |pairs: &[(&str, &str)]| sent_by_another_site(&h(pairs), PUBLIC.unwrap());
        let own = ("origin", "https://chat.example.org");
        let elsewhere = ("origin", "https://elsewhere.example");
        assert!(!other(&[]), "native apps and command line clients");
        assert!(!other(&[own]));
        assert!(!other(&[own, ("sec-fetch-site", "same-origin")]));
        assert!(other(&[elsewhere]));
        assert!(other(&[("origin", "null")]));
        assert!(other(&[elsewhere, ("sec-fetch-site", "cross-site")]));
        assert!(other(&[("sec-fetch-site", "cross-site")]));
        assert!(other(&[("sec-fetch-site", "same-site")]));
        assert!(other(&[("origin", "https://chat.example.org.evil")]));
    }

    #[test]
    fn a_post_from_this_origin_passes() {
        let ok = h(&[("origin", "https://chat.example.org")]);
        assert!(!refused(&Method::POST, &ok, PUBLIC));
        let bad = h(&[("origin", "https://chat.example.org.evil")]);
        assert!(refused(&Method::POST, &bad, PUBLIC));
    }
}
