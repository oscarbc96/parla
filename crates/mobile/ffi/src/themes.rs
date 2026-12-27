//! Imported theme files.

use std::collections::HashMap;

use crate::{ParlaCore, ParlaError};

/// One theme a slot offers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoice {
    pub name: String,
    pub label: String,
    pub selected: bool,
    pub removable: bool,
}

/// The themes of the light and the dark slot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoices {
    pub light: Vec<ThemeChoice>,
    pub dark: Vec<ThemeChoice>,
}

/// What became of an import.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ThemeImport {
    Imported { names: Vec<String> },
    Rejected { message: String },
}

#[uniffi::export]
impl ParlaCore {
    /// The themes of each slot, the picked one marked.
    pub fn theme_choices(&self) -> ThemeChoices {
        ThemeChoices {
            light: Vec::new(),
            dark: Vec::new(),
        }
    }

    /// Stores the themes of a theme file.
    pub fn import_theme(&self, bytes: Vec<u8>) -> ThemeImport {
        let _ = bytes;
        ThemeImport::Rejected {
            message: String::new(),
        }
    }

    /// Picks `name` for the dark or the light slot.
    pub fn select_theme(&self, dark: bool, name: String) -> Result<(), ParlaError> {
        let _ = (dark, name);
        Ok(())
    }

    /// Removes the imported file that holds `name`.
    pub fn remove_theme(&self, name: String) -> Result<(), ParlaError> {
        let _ = name;
        Ok(())
    }

    /// The colours of the picked theme, by token name, as 0xAARRGGBB.
    pub fn theme_colors(&self, dark: bool) -> HashMap<String, u32> {
        let _ = dark;
        HashMap::new()
    }
}
