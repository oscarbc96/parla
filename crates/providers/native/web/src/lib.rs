//! The browser transport of the native provider (design
//! `docs/specs/2026-12-05-web-client-design.md`, 4.2).
//!
//! `native` runs on two seams (`native::Runtime`, `native::EventSocket`) and
//! never names a browser API. This crate fills them for
//! wasm32-unknown-unknown:
//!
//! * [`WebRuntime`]: `spawn_local` and `setTimeout`.
//! * [`WebEventSocket`]: the browser `WebSocket`. It cannot set headers, so the
//!   first frame is `{ "type": "auth", "token": "..." }` (server capability
//!   `events_auth_frame`); the token never goes in the URL.
//! * [`fetch`]: `fetch` with `redirect: "error"`, so a bearer token never
//!   follows a redirect.
//! * [`WebSignIn`]: a full-page redirect to the server's sign-in pages (PKCE,
//!   the verifier and `state` in `sessionStorage`) and the callback that
//!   finishes it.
//! * [`WebSecrets`] and [`WebAccounts`]: the tokens and the account list in
//!   `sessionStorage` for now (design section 7: the persistent store comes
//!   with the site copy).
//!
//! What can be decided without a browser (frames, handshake outcomes, request
//! plans, redirect state, storage layout) is plain Rust with host tests; only
//! the thin calls into `web_sys` are wasm-only.

pub mod frame;
pub mod request;
pub mod sign_in;
pub mod storage;
pub mod time;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod browser;

pub use frame::{
    CLOSE_BAD_TOKEN, CLOSE_TOKEN_EXPIRED, FIRST_FRAME_WAIT, auth_frame, first_frame, handshake,
    ping_frame,
};
pub use request::{HttpRequest, HttpResponse, REDIRECT_MODE, RequestError};
pub use sign_in::{PendingSignIn, WebSignIn, callback_redirect_uri};
pub use storage::{KeyValue, MemoryKeyValue, WebAccount, WebAccounts, WebSecrets};
pub use time::timer_ms;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use browser::{
    BrowserNavigator, SessionStorage, WebEventSocket, WebFetch, WebRuntime, fetch, install_fetch,
    transport,
};
