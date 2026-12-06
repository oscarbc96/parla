//! The native provider: `domain::ChatProvider` over the Parla protocol
//! version 1 (`parla_protocol`, `docs/providers/native/protocol.md`).
//! Accounts are given by the caller (`NativeFactory::new`) or kept by the app
//! (`NativeFactory::stored`: an account index file and a `SecretStore`).
//! `NativeSignIn` is the sign-in screen: the server's own pages in the system
//! browser, then a loopback redirect (`auth` has the protocol side).

i18n::namespace!("native");

mod accounts;
mod api;
pub mod auth;
mod e2ee;
mod ext;
mod factory;
mod map;
mod permalink;
mod provider;
mod realtime;
mod richtext;
mod secrets;
pub mod sign_in;
mod webinar;

pub use factory::{NativeAccount, NativeFactory};
pub use provider::NativeProvider;
pub use secrets::{MemorySecrets, SecretStore};
pub use sign_in::NativeSignIn;

/// The provider catalog (namespace `native`).
pub fn catalog() -> &'static i18n::Catalog {
    &CATALOG
}
