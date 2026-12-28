//! The live settings of the page: loaded from the storage seam at boot, applied
//! to the theme and the language at once when they change, and saved. A storage
//! that refuses (private mode) leaves them in memory for the life of the page.

use std::rc::Rc;

use gpui::{App, Global};
use themes::ActiveTheme as _;

use crate::dom::{MemoryStorage, SettingsStorage};
use crate::loader_colors;
use crate::web_settings::{Loaded, WebSettings};

/// The global holding the settings and where they are saved.
pub struct SettingsState {
    storage: Rc<dyn SettingsStorage>,
    current: WebSettings,
    /// Languages to follow instead of the browser's, for tests.
    os: Option<Vec<String>>,
}

impl Global for SettingsState {}

impl SettingsState {
    /// Reads the stored settings, installs the state, the themes and the
    /// language catalogs (before the first window opens). `os` overrides the
    /// browser's languages (tests).
    pub fn start(
        cx: &mut App,
        storage: Rc<dyn SettingsStorage>,
        catalogs: &[&'static i18n::Catalog],
        os: Option<Vec<String>>,
    ) {
        let (current, how) = WebSettings::decode(storage.read().as_deref());
        match how {
            Loaded::Corrupt => log::warn!("the stored settings are not readable: defaults"),
            Loaded::Version(v) => log::warn!("the stored settings are version {v}: defaults"),
            Loaded::Missing | Loaded::Stored => {}
        }
        let settings = current.to_settings();
        cx.set_global(Self {
            storage,
            current,
            os,
        });
        themes::init(cx, &settings);
        // Every later change of the active theme reaches the next visit's loader.
        Self::keep_loader_colors(cx);
        themes::observe_theme(cx, Self::keep_loader_colors);
        let pref = settings.locale.pref();
        i18n::gpui::init(cx, catalogs, pref.clone());
        if let Some(os) = cx.global::<Self>().os.clone() {
            i18n::gpui::set_pref_with_os(cx, pref, &os);
        }
    }

    /// Keeps the active theme's colours for the loader, writing only when
    /// they differ from the stored ones. A refusal is not worth a warning:
    /// the loader then shows the built-in theme.
    fn keep_loader_colors(cx: &mut App) {
        let state = cx.global::<Self>();
        let value = loader_colors::encode(
            cx.theme().colors(),
            state.current.to_settings().theme.mode,
            themes::system_appearance(cx),
        );
        if state.storage.read_loader().as_deref() != Some(value.as_str()) {
            state.storage.write_loader(&value);
        }
    }

    /// Installs an in-memory state when none was started (a view built without
    /// the boot, as the tests do).
    fn ensure(cx: &mut App) {
        if !cx.has_global::<Self>() {
            cx.set_global(Self {
                storage: Rc::new(MemoryStorage::default()),
                current: WebSettings::default(),
                os: None,
            });
        }
    }

    /// The settings now in force.
    pub fn current(cx: &App) -> WebSettings {
        cx.try_global::<Self>()
            .map(|s| s.current.clone())
            .unwrap_or_default()
    }

    /// Changes the settings: applies them at once and saves them.
    pub fn update(cx: &mut App, change: impl FnOnce(&mut WebSettings)) {
        Self::ensure(cx);
        let mut next = Self::current(cx);
        change(&mut next);
        if next == Self::current(cx) {
            return;
        }
        let storage = cx.global::<Self>().storage.clone();
        cx.global_mut::<Self>().current = next.clone();
        Self::apply(cx, &next);
        // Read the storage again just before writing: a newer Parla in another
        // tab may have saved since this page loaded, and the page may not have
        // heard of it yet. Its value is never written over.
        let (_, how) = WebSettings::decode(storage.read().as_deref());
        if how.is_newer() {
            log::warn!("the stored settings are from a newer Parla: not written over");
        } else if !storage.write(&next.encode()) {
            log::warn!("the browser would not keep the settings; they last until the page closes");
        }
    }

    /// Reads the storage again (another tab changed it) and applies what differs.
    pub fn reload(cx: &mut App) {
        Self::ensure(cx);
        let storage = cx.global::<Self>().storage.clone();
        let (next, how) = WebSettings::decode(storage.read().as_deref());
        if how.is_newer() {
            // Not ours to read: this page keeps what it has.
            return;
        }
        if next == Self::current(cx) {
            return;
        }
        cx.global_mut::<Self>().current = next.clone();
        Self::apply(cx, &next);
    }

    /// The page's colour scheme changed: a theme that follows the system follows it.
    pub fn follow_appearance(cx: &mut App, appearance: gpui::WindowAppearance) {
        let settings = Self::current(cx).to_settings();
        themes::follow_appearance(cx, appearance, &settings);
    }

    fn apply(cx: &mut App, next: &WebSettings) {
        let settings = next.to_settings();
        let _ = themes::apply(cx, &settings);
        let os = cx
            .global::<Self>()
            .os
            .clone()
            .unwrap_or_else(i18n::gpui::os_languages);
        i18n::gpui::set_pref_with_os(cx, settings.locale.pref(), &os);
        cx.refresh_windows();
    }
}
