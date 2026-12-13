//! The provider registry of the mobile bridge: the only file in this crate that
//! names a provider (the core boundary test exempts it, like
//! `apps/desktop/src/providers.rs`). Wired providers come from their
//! `sign_in::SignIn` impls, the same source as the desktop provider picker;
//! planned ones are neutral data.

use std::sync::Arc;

use sign_in::SignIn;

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

/// Services on the roadmap: shown, never selectable. The desktop onboarding
/// keeps no such list, so this is the one source.
const PLANNED: [(&str, &str); 5] = [
    ("teams", "Microsoft Teams"),
    ("google-chat", "Google Chat"),
    ("mattermost", "Mattermost"),
    ("matrix", "Matrix"),
    ("discord", "Discord"),
];

/// The provider catalogs the descriptions and labels resolve through.
pub(crate) fn catalogs() -> Vec<&'static i18n::Catalog> {
    vec![slack::catalog(), native::catalog()]
}

fn option_of(id: &str, sign_in: &dyn SignIn, l: &i18n::Localizer) -> SignInOption {
    let name = sign_in.provider_name();
    SignInOption {
        id: id.into(),
        initials: sign_in::provider_initials(&name),
        description: sign_in
            .provider_description()
            .map(|d| d.resolve(l))
            .unwrap_or_default(),
        available: true,
        capabilities: sign_in
            .provider_capabilities()
            .iter()
            .map(|c| c.label(l))
            .collect(),
        name,
    }
}

pub(crate) fn sign_in_options(l: &i18n::Localizer) -> Vec<SignInOption> {
    // Only names, descriptions and capabilities are read: no sign-in runs, so
    // the runtime handle, paths and stores here are never used.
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
    let mut out = vec![
        option_of("slack", &slack_in, l),
        option_of("native", &native_in, l),
    ];
    out.extend(PLANNED.iter().map(|(id, name)| {
        SignInOption {
            id: (*id).into(),
            name: (*name).into(),
            initials: sign_in::provider_initials(name),
            description: l
                .format("mobile", &format!("mobile-provider-{id}-description"), None)
                .into_owned(),
            available: false,
            capabilities: Vec::new(),
        }
    }));
    out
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
        let options = sign_in_options(&english());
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
}
