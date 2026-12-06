//! What the page says about how it runs, from `<meta name="parla-mode">` and
//! the origin it was served from.

use crate::address::{AddressError, normalise_server_address};

/// Where the app is served from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// By a Parla Server, which is the server to sign in to.
    Embedded,
    /// From a site: the user types a server address.
    Site,
    /// The call guest page (`/call/<code>`), which never loads the app.
    Guest,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "embedded" => Some(Self::Embedded),
            "site" => Some(Self::Site),
            "guest" => Some(Self::Guest),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    /// The page has no `parla-mode` meta.
    NoMode,
    UnknownMode(String),
    /// The page origin is not a usable server address (embedded mode).
    Address(AddressError),
}

/// The boot configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootConfig {
    pub mode: Mode,
    /// The server origin: the page's own in embedded mode, none until typed otherwise.
    pub server: Option<String>,
}

impl BootConfig {
    /// From the `parla-mode` meta value and the page origin (`location.origin`).
    pub fn from_page(mode: Option<&str>, origin: &str) -> Result<Self, BootError> {
        let raw = mode.ok_or(BootError::NoMode)?;
        let mode = Mode::parse(raw).ok_or_else(|| BootError::UnknownMode(raw.to_owned()))?;
        let server = match mode {
            // `location.origin` is `null` for an opaque origin: not a server.
            Mode::Embedded if !origin.contains("://") => {
                return Err(BootError::Address(AddressError::Invalid));
            }
            Mode::Embedded => Some(normalise_server_address(origin).map_err(BootError::Address)?),
            Mode::Site | Mode::Guest => None,
        };
        Ok(Self { mode, server })
    }

    /// Whether the GPUI module loads at all (the guest page uses its own).
    pub fn loads_app(&self) -> bool {
        self.mode != Mode::Guest
    }
}
