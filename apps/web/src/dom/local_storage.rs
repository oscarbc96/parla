//! `window.localStorage` behind [`SettingsStorage`].

use super::SettingsStorage;
use crate::loader_colors;
use crate::web_settings::STORAGE_KEY;

/// The browser's `localStorage`, read fresh on each use (the window can lose
/// it between calls); every failure is a plain `None` or `false`.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalStorage;

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

impl SettingsStorage for LocalStorage {
    fn read(&self) -> Option<String> {
        storage()?.get_item(STORAGE_KEY).ok().flatten()
    }

    fn write(&self, value: &str) -> bool {
        storage().is_some_and(|s| s.set_item(STORAGE_KEY, value).is_ok())
    }

    fn read_loader(&self) -> Option<String> {
        storage()?
            .get_item(loader_colors::STORAGE_KEY)
            .ok()
            .flatten()
    }

    fn write_loader(&self, value: &str) -> bool {
        storage().is_some_and(|s| s.set_item(loader_colors::STORAGE_KEY, value).is_ok())
    }
}
