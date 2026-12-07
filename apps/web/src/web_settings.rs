//! The settings the browser keeps: language, theme and the notification
//! choices, as one versioned JSON value (no secrets). This file is IO-free:
//! [`WebSettings::encode`] and [`WebSettings::decode`] are what the storage
//! seam in `dom` carries.

use serde_json::{Value, json};
use settings::{
    DesktopNotifications, LocaleSetting, NotificationSettings, Settings, ThemeMode, ThemeSelection,
};

/// The `localStorage` key.
pub const STORAGE_KEY: &str = "parla.web.settings";
/// The layout of the value. Another version is not read (the defaults apply).
pub const VERSION: u32 = 1;

/// Whether a browser `storage` event is a settings change: it must come from
/// this browser's `localStorage` (the event also reports `sessionStorage`
/// writes), and be about our key or a clear (`None` key).
pub fn settings_changed(is_local: bool, key: Option<&str>) -> bool {
    is_local && key.is_none_or(|k| k == STORAGE_KEY)
}

/// Whether the card or chip of theme `name` is marked: in System mode both
/// configured themes are, otherwise the one of the fixed appearance (the
/// desktop's `theme_card_selected`).
pub fn theme_selected(mode: settings::ThemeMode, light: &str, dark: &str, name: &str) -> bool {
    match mode {
        settings::ThemeMode::System => name == light || name == dark,
        settings::ThemeMode::Light => name == light,
        settings::ThemeMode::Dark => name == dark,
    }
}

/// What the browser keeps; everything else is the app default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebSettings {
    pub locale: LocaleSetting,
    pub theme: ThemeSelection,
    pub notifications: NotificationSettings,
}

/// What [`WebSettings::decode`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// Nothing was stored.
    Missing,
    /// A value of this version was read (a field it could not read is the default).
    Stored,
    /// The text is not a settings value.
    Corrupt,
    /// A value of another version.
    Version(u32),
}

impl Loaded {
    /// A value written by a newer Parla: it is not read, and not written over.
    pub fn is_newer(self) -> bool {
        matches!(self, Loaded::Version(v) if v > VERSION)
    }
}

impl WebSettings {
    /// The JSON text to store.
    pub fn encode(&self) -> String {
        json!({
            "locale": self.locale,
            "notifications": {
                "desktop": self.notifications.desktop,
                "show_preview": self.notifications.show_preview,
            },
            "theme": self.theme,
            "version": VERSION,
        })
        .to_string()
    }

    /// Reads stored text. Never fails: anything unusable is the defaults, and
    /// a field that cannot be read loses only itself.
    pub fn decode(raw: Option<&str>) -> (Self, Loaded) {
        let Some(raw) = raw else {
            return (Self::default(), Loaded::Missing);
        };
        let Ok(Value::Object(top)) = serde_json::from_str::<Value>(raw) else {
            return (Self::default(), Loaded::Corrupt);
        };
        match top.get("version").and_then(Value::as_u64) {
            None => return (Self::default(), Loaded::Corrupt),
            Some(v) if v != u64::from(VERSION) => {
                return (
                    Self::default(),
                    Loaded::Version(v.try_into().unwrap_or(u32::MAX)),
                );
            }
            Some(_) => {}
        }
        let mut out = Self::default();
        if let Some(l) = field(&top, "locale") {
            out.locale = l;
        }
        if let Some(Value::Object(theme)) = top.get("theme") {
            if let Some(m) = field::<ThemeMode>(theme, "mode") {
                out.theme.mode = m;
            }
            if let Some(n) = field(theme, "light") {
                out.theme.light = n;
            }
            if let Some(n) = field(theme, "dark") {
                out.theme.dark = n;
            }
        }
        if let Some(Value::Object(n)) = top.get("notifications") {
            if let Some(d) = field::<DesktopNotifications>(n, "desktop") {
                out.notifications.desktop = d;
            }
            if let Some(p) = field(n, "show_preview") {
                out.notifications.show_preview = p;
            }
        }
        (out, Loaded::Stored)
    }

    /// The app's settings with these merged over the defaults.
    pub fn to_settings(&self) -> Settings {
        Settings {
            locale: self.locale.clone(),
            theme: self.theme.clone(),
            notifications: self.notifications.clone(),
            ..Settings::default()
        }
    }
}

fn field<T: serde::de::DeserializeOwned>(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Option<T> {
    serde_json::from_value(map.get(key)?.clone()).ok()
}
