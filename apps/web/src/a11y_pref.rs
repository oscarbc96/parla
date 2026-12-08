//! The remembered "Enable accessibility" choice. IO-free: the page reads and
//! writes the `localStorage` value, this file says what it means.

/// The `localStorage` key (its own, apart from the settings value).
pub const STORAGE_KEY: &str = "parla.web.a11y";

/// The value kept once the user pressed the button.
pub const ENABLED: &str = "on";

/// Whether the stored value means the user enabled accessibility before.
pub fn remembered(stored: Option<&str>) -> bool {
    stored == Some(ENABLED)
}
