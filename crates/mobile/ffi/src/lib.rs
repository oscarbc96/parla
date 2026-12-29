//! UniFFI bridge for the native Parla clients.
//!
//! The mobile apps (Swift/SwiftUI and Kotlin/Jetpack Compose) call the
//! provider-neutral core through this crate: settings, workspace resolution,
//! the shared screen strings and the values the first native screens need.
//! It depends on no GPUI, so it compiles for iOS and Android unchanged. Like
//! `apps/desktop`, it keeps provider names in one registry file
//! (`src/providers.rs`); everything else here stays provider-neutral.
//!
//! The exported surface is generated into Swift and Kotlin by `uniffi-bindgen`
//! (see `scripts/mobile.ts`). Add new records and methods here; the mobile
//! pipelines pick them up without hand-written glue.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex, Weak};

use settings::{ConfigPaths, Settings, SettingsStore, WorkspaceKey};

mod avatar;
mod composer;
#[cfg(feature = "fixture")]
mod fixture;
mod profile;
mod providers;
mod session;
mod sidebar;
mod signin;
mod taps;
mod themes;
mod thread;
mod timeline;
mod unsent;
mod web;
mod welcome;
pub use avatar::person_color;
pub use composer::{ComposerRequest, ComposerState, ComposerView, SendOutcome};
pub use profile::{
    MessageOutcome, PresenceKind, PresenceView, ProfileFieldView, ProfileRequest, ProfileTop,
    ProfileView, StatusView,
};
pub use providers::{
    MANUAL_FORM, SignInOption, SignInSections, sign_in_selection, wired_secret_store,
};
pub use session::{
    ChangeKind, FirstSyncList, FirstSyncListView, FirstSyncPhase, FirstSyncRowView, FirstSyncView,
    Session, SessionFailure, SessionListener, SessionProviders, SessionSource, SyncStepKind,
    SyncStepState, SyncStepView, WorkspaceEntry, WorkspaceStatus, Workspaces, header_affected,
    profile_affected, sidebar_affected, thread_affected, timeline_affected,
};
pub use sidebar::{
    SidebarKind, SidebarLevel, SidebarPresence, SidebarRequest, SidebarRowView, SidebarSectionKey,
    SidebarSectionView, SidebarShowMore, SidebarStatus, SidebarView,
};
#[cfg(feature = "test-support")]
pub use sidebar::{sidebar_select_for, sidebar_view_for};
pub use sign_in::{
    CookieHeader, CookieSnapshot, EvalOutcome, UrlOpener, WebCookie, WebHandle, WebPolicy,
    WebSignIn, WebViewSetup,
};
pub use signin::{AddStateView, PickerListener, WorkspacePicker, WorkspaceRowView};
pub use signin::{
    CandidateView, HostConfirmView, KeychainAdapter, KeychainEntry, KeychainFailure, PlatformHost,
    PlatformKeychain, ProviderEntry, ProviderFactory, SignInChoice, SignInFieldKind, SignInForm,
    SignInFormField, SignInListener, SignInService, SignInSession,
};
pub use taps::TapAction;
pub use themes::{ThemeChoice, ThemeChoices, ThemeImport};
pub use thread::{ThreadRequest, ThreadView};
pub use timeline::{
    BroadcastContext, ConversationHeader, Delivery, FilePart, FilePartKind, MessageRow,
    ReactionView, RunBlock, RunBlockKind, RunTarget, ScrollTo, TextRun, ThreadSummaryView,
    TimelineItem, TimelineItemKind, TimelineRequest, TimelineView, TopEdgeView,
};
pub use web::{CookiesResult, EvalResult, SignInWebView, WebFailure};
pub use welcome::{MobilePlatform, WelcomeFeature};

uniffi::setup_scaffolding!("parla");

// The strings both apps share (`i18n/{en,es,ca}.ftl`, ids prefixed `mobile-`).
i18n::namespace!("mobile");

/// Errors crossing the FFI boundary. `uniffi` turns each variant into a native
/// exception (`ParlaException` in Kotlin, `ParlaError` in Swift).
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum ParlaError {
    #[error("io error: {detail}")]
    Io { detail: String },
    #[error("settings error: {detail}")]
    Settings { detail: String },
    #[error("invalid input: {detail}")]
    InvalidInput { detail: String },
}

/// Static facts about the linked core, shown in the native app's diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub platform: String,
    pub data_dir: String,
}

/// A workspace plus the effective settings the native app should apply.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct WorkspaceSummary {
    pub key: String,
    pub provider: String,
    pub id: String,
    pub settings_json: String,
}

/// One mobile core instance: the data directory it owns and its loaded
/// settings. Construct it once in the app and share it from the UI layer.
#[derive(uniffi::Object)]
pub struct ParlaCore {
    paths: ConfigPaths,
    settings: session::SharedSettings,
    /// The services made here, told when the settings are loaded again.
    services: Mutex<Vec<Weak<Workspaces>>>,
    localizer: Mutex<i18n::Localizer>,
    /// The code `localizer` was built for, shared with sign-in services so
    /// their strings follow `set_locale`.
    locale: Arc<Mutex<String>>,
    /// The wired providers' name, description and capabilities, read on the
    /// first `sign_in_sections` and kept (they never change in a run).
    providers: std::sync::OnceLock<Vec<providers::ProviderMeta>>,
}

/// The localizer for a locale code: the code negotiated against the shipped
/// locales, ending in English. An unparsable code gives English.
pub(crate) fn localizer_for(code: &str) -> i18n::Localizer {
    let pref = code
        .replace('_', "-")
        .parse::<i18n::LanguageIdentifier>()
        .map_or(i18n::LocalePref::System, i18n::LocalePref::Code);
    let chain = i18n::chain(&pref, &[], i18n::LocaleSet::embedded());
    let mut catalogs: Vec<&'static i18n::Catalog> = vec![&CATALOG];
    catalogs.extend(providers::catalogs());
    i18n::Localizer::new(chain, &catalogs).expect("the mobile catalog has an English source")
}

impl ParlaCore {
    fn serialize(settings: &Settings) -> Result<String, ParlaError> {
        serde_json::to_string(settings).map_err(|e| ParlaError::Settings {
            detail: e.to_string(),
        })
    }

    fn parse_workspace(key: &str) -> Result<WorkspaceKey, ParlaError> {
        WorkspaceKey::from_str(key).map_err(|detail| ParlaError::InvalidInput { detail })
    }

    /// A `Workspaces` over the providers `source` builds, reading this core's
    /// settings.
    #[doc(hidden)]
    pub fn workspaces_with(
        &self,
        source: SessionSource,
        state_dir: Option<PathBuf>,
    ) -> Result<Arc<Workspaces>, ParlaError> {
        let service = Workspaces::build(
            self.locale.clone(),
            source,
            state_dir,
            Some(self.settings.clone()),
        )?;
        let mut services = self.services.lock().unwrap_or_else(|p| p.into_inner());
        services.retain(|s| s.strong_count() > 0);
        services.push(Arc::downgrade(&service));
        Ok(service)
    }

    fn settings(&self) -> std::sync::MutexGuard<'_, SettingsStore> {
        self.settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[uniffi::export]
impl ParlaCore {
    /// Opens (or creates) the app's configuration under `data_dir` and loads
    /// the effective settings.
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Result<Arc<Self>, ParlaError> {
        if data_dir.trim().is_empty() {
            return Err(ParlaError::InvalidInput {
                detail: "data_dir must not be empty".into(),
            });
        }
        let paths = ConfigPaths::at(PathBuf::from(&data_dir));
        paths.ensure_exists().map_err(|e| ParlaError::Io {
            detail: e.to_string(),
        })?;
        let settings = SettingsStore::load(paths.clone());
        Ok(Arc::new(Self {
            paths,
            settings: Arc::new(Mutex::new(settings)),
            services: Mutex::new(Vec::new()),
            localizer: Mutex::new(localizer_for("en")),
            locale: Arc::new(Mutex::new("en".to_string())),
            providers: std::sync::OnceLock::new(),
        }))
    }

    /// Linked core version, platform and data directory.
    pub fn info(&self) -> AppInfo {
        AppInfo {
            name: "Parla".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            platform: std::env::consts::OS.into(),
            data_dir: self.paths.root.display().to_string(),
        }
    }

    /// A cheap round trip the app can call on start to prove the bridge and
    /// the core are alive.
    pub fn ping(&self) -> String {
        format!("pong from Parla {}", env!("CARGO_PKG_VERSION"))
    }

    /// The services the sign-in flow offers, view-ready in the current
    /// language: the wired ones (built from the registered sign-ins), the
    /// planned ones (not available yet) and the id selected by default. Names
    /// are brand names.
    pub fn sign_in_sections(&self) -> SignInSections {
        let l = self.localizer.lock().unwrap_or_else(|p| p.into_inner());
        providers::sign_in_sections(self.providers.get_or_init(providers::provider_meta), &l)
    }

    /// The Welcome screen's reasons, in the current language, with the wording
    /// of `platform` (where the keys live).
    pub fn welcome_features(&self, platform: MobilePlatform) -> Vec<WelcomeFeature> {
        let l = self.localizer.lock().unwrap_or_else(|p| p.into_inner());
        welcome::features(&l, platform)
    }

    /// Switches the language of `localize` to `code` (`en`, `es-ES`, `ca`...).
    /// A language Parla does not ship, or a malformed code, gives English.
    pub fn set_locale(&self, code: String) {
        *self.localizer.lock().unwrap_or_else(|p| p.into_inner()) = localizer_for(&code);
        *self.locale.lock().unwrap_or_else(|p| p.into_inner()) = code;
    }

    /// The shared mobile string `id` in the current language, with the Fluent
    /// `args` filled in. An id the catalog lacks comes back as the id itself.
    pub fn localize(&self, id: String, args: std::collections::HashMap<String, String>) -> String {
        let localizer = self.localizer.lock().unwrap_or_else(|p| p.into_inner());
        // Phone-specific wording first, then the strings shared with the desktop.
        let ns = ["mobile", "i18n"]
            .into_iter()
            .find(|ns| localizer.has(ns, &id));
        let Some(ns) = ns else {
            return id;
        };
        let mut fluent = i18n::FluentArgs::with_capacity(args.len());
        for (name, value) in &args {
            // A value that is a number is passed as one, so plural ids select.
            match value.parse::<f64>() {
                Ok(n) if n.is_finite() => fluent.set(name.as_str(), n),
                _ => fluent.set(name.as_str(), value.as_str()),
            }
        }
        localizer.format(ns, &id, Some(&fluent)).into_owned()
    }

    /// A sign-in service over the wired providers, with their accounts under
    /// the data directory and their secrets in `keychain`. Each call makes a
    /// service with its own bridge thread; keep one for the sign-in screen.
    /// `Io` when the thread cannot start. `web_view` (default false) says the
    /// app can host an in-app web view: only then are web sign-in options
    /// listed (`SignInChoice.web`), to start with `start_web`.
    #[uniffi::method(default(web_view = false))]
    pub fn sign_in(
        &self,
        host: Arc<dyn PlatformHost>,
        keychain: Arc<dyn PlatformKeychain>,
        web_view: bool,
    ) -> Result<Arc<SignInService>, ParlaError> {
        let data_dir = self.paths.root.clone();
        SignInService::with_providers_web(
            self.locale.clone(),
            host,
            Box::new(move |rt| providers::wired(rt, &data_dir, keychain)),
            web_view,
        )
    }

    /// The saved workspaces of the wired providers, with their accounts under
    /// the data directory and their secrets in `keychain`. Each call makes a
    /// service with its own session thread; keep one for the app's lifetime.
    /// `Io` when the thread cannot start.
    pub fn workspaces(
        &self,
        keychain: Arc<dyn PlatformKeychain>,
    ) -> Result<Arc<Workspaces>, ParlaError> {
        let data_dir = self.paths.root.clone();
        let state_dir = data_dir.clone();
        self.workspaces_with(
            Box::new(move |rt| providers::session_providers(rt, &data_dir, keychain)),
            Some(state_dir),
        )
    }

    /// The effective settings as JSON, matching `settings.json`.
    pub fn settings_json(&self) -> Result<String, ParlaError> {
        Self::serialize(self.settings().current())
    }

    /// Effective settings for a workspace (`<provider>/<id>`), with its
    /// `workspaces/<provider>/<id>.json` layered on top.
    pub fn workspace(&self, key: String) -> Result<WorkspaceSummary, ParlaError> {
        let key = Self::parse_workspace(&key)?;
        let settings = self.settings().for_workspace(&key);
        Ok(WorkspaceSummary {
            key: key.to_string(),
            provider: key.provider.0.clone(),
            id: key.id.0.clone(),
            settings_json: Self::serialize(&settings)?,
        })
    }

    /// Writes one value into `settings.json`, keeping comments and every other
    /// key, then reloads. `pointer` is a JSON pointer such as `/theme/mode`
    /// and `value_json` is the JSON encoding of the new value (`"dark"`).
    pub fn set_setting(&self, pointer: String, value_json: String) -> Result<(), ParlaError> {
        let path: Vec<&str> = pointer
            .strip_prefix('/')
            .ok_or_else(|| ParlaError::InvalidInput {
                detail: format!("settings pointer {pointer:?} must start with '/'"),
            })?
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if path.is_empty() {
            return Err(ParlaError::InvalidInput {
                detail: format!("settings pointer {pointer:?} names no key"),
            });
        }
        serde_json::from_str::<serde_json::Value>(&value_json).map_err(|e| {
            ParlaError::InvalidInput {
                detail: format!("value_json is not JSON: {e}"),
            }
        })?;
        let written =
            settings::edit_file(&self.paths.settings, &path, &value_json).map_err(|e| {
                ParlaError::Io {
                    detail: e.to_string(),
                }
            })?;
        if !written {
            return Err(ParlaError::Settings {
                detail: format!("{} is not a JSON object", self.paths.settings.display()),
            });
        }
        self.reload()
    }

    /// Re-reads `settings.json` and the workspace files after an external edit
    /// (an app coming back to the foreground, a file synced by the user). An
    /// open session whose sidebar settings changed reports
    /// `ChangeKind::SidebarSettings`.
    pub fn reload(&self) -> Result<(), ParlaError> {
        let outcome = {
            let mut settings = self.settings();
            let outcome = settings.reload();
            // Drops the cached workspace layers, which `reload` does not read.
            settings.note_workspace_changed();
            outcome
        };
        let services: Vec<_> = self
            .services
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for service in services {
            service.settings_changed();
        }
        match outcome {
            settings::ReloadOutcome::Rejected(error) => Err(ParlaError::Settings {
                detail: error.to_string(),
            }),
            settings::ReloadOutcome::Unchanged | settings::ReloadOutcome::Changed => Ok(()),
        }
    }

    /// Keys in `settings.json` the core does not read (usually typos).
    pub fn warnings(&self) -> Vec<String> {
        self.settings().warnings().to_vec()
    }
}
