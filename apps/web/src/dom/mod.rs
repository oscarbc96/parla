//! The page seams: what the app asks of the browser, as small traits the host
//! tests fake. The `web_sys` side lives in the wasm-only files below.

use std::cell::{Cell, RefCell};

#[cfg(target_arch = "wasm32")]
mod local_storage;

#[cfg(target_arch = "wasm32")]
pub use local_storage::LocalStorage;

/// Where the browser keeps the settings: one text value under one key.
/// A storage that is missing, full or blocked (private mode) reads nothing and
/// refuses writes; it never panics, and the caller keeps its values in memory.
pub trait SettingsStorage {
    /// The stored text, or `None` when there is none or storage is unavailable.
    fn read(&self) -> Option<String>;
    /// Stores `value`; `false` when the browser refused.
    fn write(&self, value: &str) -> bool;
}

/// A [`SettingsStorage`] in memory, for tests and as the fallback where the
/// browser has none.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    value: RefCell<Option<String>>,
    unavailable: Cell<bool>,
}

impl MemoryStorage {
    /// A storage that throws on every use, as `localStorage` does in some
    /// private windows.
    pub fn unavailable() -> Self {
        Self {
            value: RefCell::new(None),
            unavailable: Cell::new(true),
        }
    }

    /// The key the browser implementation uses (the memory one has one slot).
    pub fn key(&self) -> &'static str {
        crate::web_settings::STORAGE_KEY
    }
}

impl SettingsStorage for MemoryStorage {
    fn read(&self) -> Option<String> {
        if self.unavailable.get() {
            return None;
        }
        self.value.borrow().clone()
    }

    fn write(&self, value: &str) -> bool {
        if self.unavailable.get() {
            return false;
        }
        *self.value.borrow_mut() = Some(value.to_owned());
        true
    }
}
