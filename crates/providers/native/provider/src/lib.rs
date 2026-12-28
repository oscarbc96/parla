//! The native provider: `domain::ChatProvider` over the Parla protocol
//! version 1 (`protocol`, `docs/providers/native/protocol.md`).
//! Accounts are given by the caller (`NativeFactory::new`) or kept by the app
//! (`NativeFactory::stored`: an account index file and a `SecretStore`).
//! `NativeSignIn` is the sign-in screen: the server's own pages in the system
//! browser, then a loopback redirect (`auth` has the protocol side).
//!
//! The provider runs on two seams, [`Runtime`] and [`EventSocket`]; the
//! default feature `desktop` brings tokio, tokio-tungstenite, the loopback
//! sign-in and the account file. Without it the crate builds for the browser
//! (`native_web` supplies the seams).

i18n::namespace!("native");

#[cfg(feature = "desktop")]
mod accounts;
mod api;
pub mod auth;
#[cfg(feature = "desktop")]
mod desktop;
mod e2ee;
mod ext;
mod factory;
pub mod http;
mod map;
mod permalink;
mod provider;
mod realtime;
mod richtext;
mod runtime;
mod secrets;
pub mod send;
#[cfg(feature = "desktop")]
pub mod sign_in;
mod signals;
mod webinar;

pub use e2ee::{IdentityStore, key_entry as call_key_entry};
pub use ext::{codec, encoder, parser};
pub use factory::{NativeAccount, NativeFactory, SignedIn, signed_in};
pub use provider::NativeProvider;
pub use runtime::{EventSocket, Runtime, SocketError, SocketMessage, SocketStream, Transport};
#[cfg(feature = "desktop")]
pub use secrets::KeychainSecrets;
pub use secrets::{
    KEYCHAIN_ACCOUNT, MemorySecrets, SecretStore, decode as decode_tokens, encode as encode_tokens,
    keychain_url,
};
#[cfg(feature = "desktop")]
pub use sign_in::NativeSignIn;

/// The provider catalog (namespace `native`).
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}
