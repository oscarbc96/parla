//! The provider registry of the mobile bridge: the only file in this crate that
//! names a provider (the core boundary test exempts it, like
//! `apps/desktop/src/providers.rs`). Wired providers come from their
//! `sign_in::SignIn` impls, the same source as the desktop provider picker;
//! planned ones are neutral data
//! (`sign_in::PLANNED_SERVICES`).

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use futures::future::BoxFuture;
use sign_in::{SignIn, SignInText};
use slack::{CredentialBackend, CredentialSource};
use slack_auth::{AuthError, CredentialStore, KeychainStore, WorkspaceCredentials};
use zeroize::Zeroizing;

use crate::signin::{KeychainAdapter, PlatformKeychain, keychain_error};

/// One service on the "Choose where you chat" screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInOption {
    /// A stable id (`slack`, `native`, `teams`...), never shown.
    pub id: String,
    /// The brand name, shown as is.
    pub name: String,
    /// Two letters for the tile.
    pub initials: String,
    /// One line under the name, in the current language.
    pub description: String,
    /// Wired providers can be signed in to; planned ones are listed dimmed.
    pub available: bool,
    /// Capability chip labels in the current language; empty for planned ones.
    pub capabilities: Vec<String>,
}

/// The provider catalogs the descriptions and labels resolve through.
pub(crate) fn catalogs() -> Vec<&'static i18n::Catalog> {
    vec![slack::catalog(), native::catalog()]
}

/// What a wired provider's sign-in says about itself, before localising: read
/// once per core, then turned into view-ready text on every call so a language
/// change shows without rebuilding anything.
pub(crate) struct ProviderMeta {
    id: &'static str,
    name: String,
    initials: String,
    description: Option<sign_in::SignInText>,
    capabilities: &'static [sign_in::Capability],
}

fn meta_of(id: &'static str, sign_in: &dyn SignIn) -> ProviderMeta {
    let name = sign_in.provider_name();
    ProviderMeta {
        id,
        initials: sign_in::provider_initials(&name),
        description: sign_in.provider_description(),
        capabilities: sign_in.provider_capabilities(),
        name,
    }
}

/// The metadata of the wired providers. Only names, descriptions and
/// capabilities are read: no sign-in runs, so the runtime handle, paths and
/// stores are never used. The sign-ins are built on a thread of their own with
/// its own current-thread runtime, so this cannot panic inside the caller's
/// tokio context, and nothing of them outlives the call.
pub(crate) fn provider_meta() -> Vec<ProviderMeta> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("a current-thread runtime");
                let handle = rt.handle().clone();
                let slack_in = slack::SlackSignIn::new(
                    handle.clone(),
                    std::path::PathBuf::new(),
                    Arc::new(slack_auth::MemoryStore::default()),
                );
                let native_in = native::NativeSignIn::new(
                    handle,
                    std::path::PathBuf::new(),
                    Arc::new(native::MemorySecrets::default()),
                );
                vec![meta_of("slack", &slack_in), meta_of("native", &native_in)]
            })
            .join()
            .expect("the provider metadata thread")
    })
}

/// The sign-in screen's content: what can be picked, what is only planned, and
/// the service selected when the screen opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SignInSections {
    /// Wired providers, in order.
    pub available: Vec<SignInOption>,
    /// Roadmap services, shown dimmed and never selectable.
    pub planned: Vec<SignInOption>,
    /// The first available provider; `None` when nothing is wired.
    pub default_id: Option<String>,
}

/// The selection after the user picks `picked`: `Some(picked)` when it is the
/// id of an available service, otherwise `current` unchanged. A planned or
/// unknown id never becomes the selection; both apps call this instead of
/// repeating the rule.
#[uniffi::export]
pub fn sign_in_selection(
    sections: SignInSections,
    current: Option<String>,
    picked: String,
) -> Option<String> {
    if sections.available.iter().any(|o| o.id == picked) {
        Some(picked)
    } else {
        current
    }
}

/// The sections in the language of `l`.
pub(crate) fn sign_in_sections(meta: &[ProviderMeta], l: &i18n::Localizer) -> SignInSections {
    let (available, planned): (Vec<_>, Vec<_>) = sign_in_options(meta, l)
        .into_iter()
        .partition(|o| o.available);
    SignInSections {
        default_id: available.first().map(|o| o.id.clone()),
        available,
        planned,
    }
}

/// The options in the language of `l`: wired providers first, then the planned.
fn sign_in_options(meta: &[ProviderMeta], l: &i18n::Localizer) -> Vec<SignInOption> {
    let mut out: Vec<SignInOption> = meta
        .iter()
        .map(|m| SignInOption {
            id: m.id.into(),
            name: m.name.clone(),
            initials: m.initials.clone(),
            description: m
                .description
                .as_ref()
                .map(|d| d.resolve(l))
                .unwrap_or_default(),
            available: true,
            capabilities: m.capabilities.iter().map(|c| c.label(l)).collect(),
        })
        .collect();
    out.extend(sign_in::PLANNED_SERVICES.iter().map(|p| SignInOption {
        id: p.id.into(),
        name: p.name.into(),
        initials: sign_in::provider_initials(p.name),
        description: p.description(l),
        available: false,
        capabilities: Vec::new(),
    }));
    out
}

/// A generic sign-in failure ("Sign-in was interrupted."), for outcomes the
/// mobile flow cannot show yet.
pub(crate) fn interrupted_text() -> SignInText {
    i18n::LocalizedText::new("slack", "signin-error-interrupted").into()
}

/// "The session has expired.", for a refresh that needs the user again.
pub(crate) fn expired_text() -> SignInText {
    i18n::LocalizedText::new("slack", "signin-error-expired").into()
}

/// The wired providers' sign-ins over the app's keychain, with their account
/// files under `data_dir` (`accounts.json`, `native_accounts.json`, as the
/// desktop). Built on the bridge thread: the sign-ins are `!Send`.
pub(crate) fn wired(
    rt: tokio::runtime::Handle,
    data_dir: &Path,
    keychain: Arc<dyn PlatformKeychain>,
) -> Vec<(String, Rc<dyn SignIn>)> {
    let adapter = KeychainAdapter::new(keychain);
    let slack_in = slack::SlackSignIn::new(
        rt.clone(),
        data_dir.join("accounts.json"),
        Arc::new(SlackKeychain(KeychainStore::new(adapter.clone()))),
    );
    let native_in = native::NativeSignIn::new(
        rt,
        data_dir.join("native_accounts.json"),
        Arc::new(NativeKeychain(adapter)),
    );
    vec![
        ("slack".to_string(), Rc::new(slack_in) as Rc<dyn SignIn>),
        ("native".to_string(), Rc::new(native_in)),
    ]
}

/// The Slack credential store over the platform keychain.
struct SlackKeychain(KeychainStore<KeychainAdapter>);

impl CredentialSource for SlackKeychain {
    fn load<'a>(
        &'a self,
        ws: &'a settings::WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<WorkspaceCredentials>, AuthError>> {
        Box::pin(CredentialStore::load(&self.0, ws))
    }
}

impl CredentialBackend for SlackKeychain {
    fn save<'a>(&'a self, c: &'a WorkspaceCredentials) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(CredentialStore::save(&self.0, c))
    }

    fn delete<'a>(
        &'a self,
        ws: &'a settings::WorkspaceKey,
    ) -> BoxFuture<'a, Result<(), AuthError>> {
        Box::pin(CredentialStore::delete(&self.0, ws))
    }
}

/// The native provider's secret store over the platform keychain. The desktop
/// store (`apps/desktop/src/providers.rs`) cannot move down: it hops to GPUI's
/// main thread, while the platform keychain here is a plain `Send + Sync`
/// callback. Both use `native::keychain_url`, so the entries are laid out alike.
struct NativeKeychain(KeychainAdapter);

impl native::SecretStore for NativeKeychain {
    fn load<'a>(
        &'a self,
        ws: &'a settings::WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        let found = self
            .0
            .platform()
            .read(native::keychain_url(ws))
            .map(|f| f.map(|e| Zeroizing::new(e.secret)))
            .map_err(|e| keychain_error(e).to_string());
        Box::pin(std::future::ready(found))
    }

    fn save<'a>(
        &'a self,
        ws: &'a settings::WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        let done = self
            .0
            .write_secret(&native::keychain_url(ws), native::KEYCHAIN_ACCOUNT, secret)
            .map_err(|e| keychain_error(e).to_string());
        Box::pin(std::future::ready(done))
    }

    fn delete<'a>(&'a self, ws: &'a settings::WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        let done = self
            .0
            .platform()
            .delete(native::keychain_url(ws))
            .map_err(|e| keychain_error(e).to_string());
        Box::pin(std::future::ready(done))
    }
}

/// The native provider's secret store over `keychain`, for tests of its layout.
#[doc(hidden)]
pub fn wired_secret_store(keychain: Arc<dyn PlatformKeychain>) -> Arc<dyn native::SecretStore> {
    Arc::new(NativeKeychain(KeychainAdapter::new(keychain)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english() -> i18n::Localizer {
        let mut catalogs = catalogs();
        catalogs.push(&crate::CATALOG);
        i18n::Localizer::new(vec!["en".parse().unwrap()], &catalogs).unwrap()
    }

    #[test]
    fn available_options_come_from_the_registered_sign_ins() {
        let options = sign_in_options(&provider_meta(), &english());
        let slack = options.iter().find(|o| o.id == "slack").expect("slack");
        assert_eq!(slack.name, "Slack");
        assert_eq!(slack.description, "Workspaces and Enterprise Grid");
        assert_eq!(
            slack.capabilities,
            ["Messages", "Threads", "Live calls", "Files"]
        );
        let native = options.iter().find(|o| o.id == "native").expect("native");
        assert_eq!(native.name, "Parla Server");
        assert_eq!(native.initials, "PS");
        assert_eq!(
            native.capabilities,
            ["Messages", "Threads", "Calls", "Files"]
        );
    }

    #[test]
    fn sections_list_wired_providers_then_planned_in_order() {
        let options = sign_in_options(&provider_meta(), &english());
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids[..2], ["slack", "native"]);
        assert_eq!(ids[2], "teams");
    }

    #[test]
    fn metadata_builds_inside_a_tokio_runtime() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let meta = rt.block_on(async { provider_meta() });
        assert!(meta.iter().any(|m| m.id == "slack"));
    }
}
