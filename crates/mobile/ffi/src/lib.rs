//! UniFFI bridge for the native Parla clients.
//!
//! The mobile apps (Swift/SwiftUI and Kotlin/Jetpack Compose) call the
//! provider-neutral core through this crate: settings, workspace resolution and
//! the values the first native screens need. It deliberately depends on no
//! provider crate and no GPUI, so it compiles for iOS and Android unchanged.
//!
//! The exported surface is generated into Swift and Kotlin by `uniffi-bindgen`
//! (see `scripts/mobile.ts`). Add new records and methods here; the mobile
//! pipelines pick them up without hand-written glue.

use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use settings::{ConfigPaths, Settings, SettingsStore, WorkspaceKey};

uniffi::setup_scaffolding!("parla");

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
    settings: Mutex<SettingsStore>,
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
            settings: Mutex::new(settings),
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

    /// Re-reads `settings.json` after an external edit (an app coming back to
    /// the foreground, a file synced by the user).
    pub fn reload(&self) -> Result<(), ParlaError> {
        let mut settings = self.settings();
        match settings.reload() {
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
