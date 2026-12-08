//! The plain types of the "open conversation links in Parla" setting: the seam
//! over the OS's URL-scheme handlers and the status of this build. The handler
//! itself (`LinkHandlers`) stays in the `parla` crate, which re-exports these.

/// The OS's URL-scheme handlers, behind a seam so tests never touch the real
/// ones. An app is named by its identifier (a bundle id on macOS).
pub trait SchemeHandlers {
    /// The app the OS sends `scheme` links to now, if any.
    fn handler(&self, scheme: &str) -> anyhow::Result<Option<String>>;
    /// Makes `app` the default handler of `scheme`.
    fn set_handler(&self, scheme: &str, app: &str) -> anyhow::Result<()>;
    /// Opens `url` in `app`.
    fn open_with(&self, url: &str, app: &str) -> anyhow::Result<()>;
}

/// Why this build cannot handle provider links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// macOS, but not running from an installed app bundle.
    NotBundled,
    /// Linux: no desktop entry to register with `xdg-mime`.
    Linux,
    /// Windows: not supported yet.
    Windows,
}

/// What the Settings switch can do on this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkHandlerStatus {
    Available,
    Unavailable(Unavailable),
}

impl LinkHandlerStatus {
    /// The platform's answer before anything is installed (the tests and the
    /// visual harness, which pin it per platform).
    pub fn platform() -> Self {
        if cfg!(target_os = "macos") {
            Self::Available
        } else if cfg!(target_os = "linux") {
            Self::Unavailable(Unavailable::Linux)
        } else {
            Self::Unavailable(Unavailable::Windows)
        }
    }
}
