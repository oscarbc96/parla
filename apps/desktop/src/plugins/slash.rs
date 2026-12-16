//! The slash commands of the installed plugins, for the composer's `/` menu
//! and for running them. The menu reads [`PluginSlashCommands`]; this keeps
//! it in step with the installed, enabled plugins: once when a session starts
//! (after the installed packages are read) and whenever the settings change
//! (a plugin turned on or off, installed or removed). Nothing is polled.

use std::sync::Arc;

use components::slash_menu::{PluginSlash, PluginSlashCommands};
use gpui::App;
use settings::SettingsStore;

/// Sets the global from the manager's loaded plugins, when it differs.
pub fn sync(cx: &mut App) {
    let Some(manager) = cx.try_global::<super::PluginManager>().cloned() else {
        return;
    };
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    let list: Vec<PluginSlash> = manager
        .slash_commands(&store.current().plugins)
        .into_iter()
        .map(|c| PluginSlash {
            name: c.command.into(),
            description: c.description.into(),
            plugin: c.name.into(),
        })
        .collect();
    let same = cx
        .try_global::<PluginSlashCommands>()
        .is_some_and(|g| g.0.as_ref() == list.as_slice());
    if !same {
        cx.set_global(PluginSlashCommands(Arc::from(list)));
    }
}

/// Reads the installed packages once (a no-op after the first time), then
/// [`sync`]s. Runs in the background; with no runtime it only syncs.
pub fn sync_after_load(cx: &mut App) {
    let Some(manager) = cx.try_global::<super::PluginManager>().cloned() else {
        return;
    };
    let Some(handle) = crate::runtime::handle(cx) else {
        sync(cx);
        return;
    };
    let plugins = cx
        .try_global::<SettingsStore>()
        .map(|s| s.current().plugins.clone())
        .unwrap_or_default();
    cx.spawn(async move |cx| {
        let _ = super::manager::on_runtime(
            Some(handle),
            async move { manager.refresh(&plugins).await },
        )
        .await;
        cx.update(sync);
    })
    .detach();
}

/// Keeps the global in step with the settings; call once at startup.
pub fn watch(cx: &mut App) {
    cx.observe_global::<SettingsStore>(sync_after_load).detach();
}
