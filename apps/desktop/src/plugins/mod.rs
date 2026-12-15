//! The official GIF provider plugins, wired to the app. The runtime lives in
//! the `plugin_runtime` crate (`crates/desktop/plugin_runtime`); this module re-exports it at
//! the old paths and holds the few pieces that need the app's own types: the
//! settings window, the write-confirm window and the main window's banner.

pub use ::plugin_runtime::*;

pub mod slash;

use std::sync::Arc;

use gpui::App;
use settings::ConfigPaths;

/// The callbacks the runtime takes from the app.
fn hooks() -> HostHooks {
    HostHooks {
        open_plugin_settings: |cx| {
            crate::app_state::open_settings_page(cx, crate::settings_window::Page::Plugins)
        },
        decline_plugin: crate::write_confirm_window::decline_plugin,
        plugins_changed: slash::sync_after_load,
    }
}

/// Installs the manager and the picker's source. Does no work until the first
/// picker or Settings call; the catalog is the only thing this build knows.
pub fn install(cx: &mut App, paths: &ConfigPaths) {
    let sqlite = cx
        .try_global::<crate::root_view::SqliteHandle>()
        .map(|h| h.0.clone());
    let confirmer = Arc::new(crate::write_confirm_window::WindowConfirmer::new(
        crate::mcp_backend::Hop::start(cx),
    ));
    ::plugin_runtime::install(
        cx,
        paths,
        InstallHost {
            hooks: hooks(),
            confirmer,
            sqlite,
        },
    );
    slash::watch(cx);
}

/// The plugin UI bridge; installing it also lends the runtime the app's
/// callbacks.
pub mod ui {
    pub use ::plugin_runtime::ui::*;

    pub fn install(cx: &mut gpui::App) {
        cx.set_global(super::hooks());
        ::plugin_runtime::ui::install(cx);
    }
}

/// Plugin safe mode: the crate's marker and notice, plus the three pieces
/// that touch the main window's [`ConfigBanner`](crate::toast::ConfigBanner).
pub mod safe_mode {
    use client_plugin_host::install::{SettingsFile, SettingsWriter as _};
    use gpui::{AnyElement, App, Window};

    pub use ::plugin_runtime::safe_mode::*;

    /// Logs what [`recover`] did, one warning per plugin, and queues the main
    /// window's notice. Call once the log is open and the banner exists.
    pub fn show_notice(recovered: Recovered, cx: &mut App) {
        for p in &recovered.plugins {
            crate::log::warn(&format!(
                "plugin {} turned off: the previous run closed while loading it",
                p.id
            ));
        }
        for (id, kind) in &recovered.failed {
            crate::log::warn(&format!("plugin {id}: cannot save the setting: {kind}"));
        }
        if recovered.plugins.is_empty() {
            return;
        }
        let banner = cx.global_mut::<crate::toast::ConfigBanner>();
        banner.plugins_off.extend(recovered.plugins);
        banner.plugins_off.truncate(MAX_LISTED);
    }

    /// **Turn it back on**: writes `plugins.<id>.enabled = true` (the settings
    /// watcher applies it) and closes the notice.
    pub fn turn_back_on(id: &str, cx: &mut App) {
        let file = crate::app_state::config_paths(cx).map(|p| p.settings);
        if let Some(file) = file
            && let Err(e) = SettingsFile(file).set_enabled(id, true)
        {
            crate::log::warn(&format!(
                "plugin {id}: cannot save the setting: {}",
                e.kind()
            ));
        }
        dismiss(id, cx);
    }

    /// Closes the notice of plugin `id`.
    pub fn dismiss(id: &str, cx: &mut App) {
        cx.global_mut::<crate::toast::ConfigBanner>()
            .plugins_off
            .retain(|p| p.id != id);
    }

    /// The notice over a scrim on the whole window, in the crash dialog's
    /// style (see [`::plugin_runtime::safe_mode::render`]).
    pub fn render(name: &str, actions: NoticeActions, window: &Window, cx: &App) -> AnyElement {
        ::plugin_runtime::safe_mode::render(
            name,
            actions,
            crate::crash_dialog::over_scrim,
            window,
            cx,
        )
    }
}
