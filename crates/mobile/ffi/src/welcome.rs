//! The Welcome screen's reasons, composed here so iOS and Android show the
//! same rows and only differ where the platform does (where the keys live).

/// The phone platform asking, for the wording that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MobilePlatform {
    Ios,
    Android,
}

/// One reason on the Welcome screen, ready to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WelcomeFeature {
    /// A stable id, never shown.
    pub id: String,
    /// A neutral icon id (`battery`, `encrypted`, `workspaces`) the app maps
    /// to its own symbol set.
    pub icon: String,
    pub title: String,
    pub body: String,
}

fn text(l: &i18n::Localizer, ns: &str, id: &str, args: Option<&i18n::FluentArgs>) -> String {
    l.format(ns, id, args).into_owned()
}

/// The rows in the language of `l`, worded for `platform`.
pub(crate) fn features(l: &i18n::Localizer, platform: MobilePlatform) -> Vec<WelcomeFeature> {
    let keystore_id = match platform {
        MobilePlatform::Ios => "mobile-keystore-ios",
        MobilePlatform::Android => "mobile-keystore-android",
    };
    let mut args = i18n::FluentArgs::new();
    args.set("keystore", text(l, "mobile", keystore_id, None));
    let row = |id: &str, title: String, body: String| WelcomeFeature {
        id: id.into(),
        icon: id.into(),
        title,
        body,
    };
    vec![
        row(
            "battery",
            text(l, "mobile", "mobile-welcome-battery-title", None),
            text(l, "mobile", "mobile-welcome-battery-text", None),
        ),
        row(
            "encrypted",
            text(l, "i18n", "onboarding-value-encrypted-title", None),
            text(l, "mobile", "mobile-welcome-encrypted-text", Some(&args)),
        ),
        row(
            "workspaces",
            text(l, "i18n", "onboarding-value-workspaces-title", None),
            text(l, "mobile", "mobile-welcome-workspaces-text", None),
        ),
    ]
}
