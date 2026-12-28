//! What the page says about how it runs, from `<meta name="parla-mode">` and
//! `<meta name="parla-base">` (the server's public address of the app, which
//! carries any path prefix of a reverse proxy).

use url::Url;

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
    /// The public demo of a static site: an invented workspace, no server.
    Demo,
}

impl Mode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "embedded" => Some(Self::Embedded),
            "site" => Some(Self::Site),
            "guest" => Some(Self::Guest),
            "demo" => Some(Self::Demo),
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
    /// The server to sign in to: the public address the server injected (with
    /// its path prefix), none until typed in site mode.
    pub server: Option<String>,
    /// The path the app is served under, with both slashes (`/app/`, or
    /// `/parla/app/` behind a prefix).
    base_path: String,
    /// The app's address as the OAuth redirect must name it: the public
    /// address when a server serves it, the page's own origin on a site.
    app_url: String,
}

impl BootConfig {
    /// From the `parla-mode` meta value, the `parla-base` meta value (an
    /// absolute address, or a path taken against `origin`) and the page origin
    /// (`location.origin`).
    pub fn from_page(mode: Option<&str>, base: &str, origin: &str) -> Result<Self, BootError> {
        let raw = mode.ok_or(BootError::NoMode)?;
        let mode = Mode::parse(raw).ok_or_else(|| BootError::UnknownMode(raw.to_owned()))?;
        let resolved = if base.contains("://") {
            Url::parse(base).ok()
        } else {
            Url::parse(origin).ok().and_then(|o| o.join(base).ok())
        };
        let fallback = || "/app/".to_owned();
        let with_slash = |p: &str| {
            if p.ends_with('/') {
                p.to_owned()
            } else {
                format!("{p}/")
            }
        };
        let (server, base_path, app_url) = match mode {
            Mode::Embedded => {
                let url = resolved.ok_or(BootError::Address(AddressError::Invalid))?;
                // The server's own origin must be one the app may talk to.
                let host = normalise_server_address(&url.origin().ascii_serialization())
                    .map_err(BootError::Address)?;
                let path = with_slash(url.path());
                let prefix = path
                    .strip_suffix("/app/")
                    .ok_or(BootError::Address(AddressError::Invalid))?;
                let app_url = format!("{host}{path}");
                (Some(format!("{host}{prefix}")), path, app_url)
            }
            Mode::Site | Mode::Guest | Mode::Demo => {
                let path = resolved.map_or_else(fallback, |u| with_slash(u.path()));
                let app_url = format!("{}{path}", origin.trim_end_matches('/'));
                (None, path, app_url)
            }
        };
        Ok(Self {
            mode,
            server,
            base_path,
            app_url,
        })
    }

    /// The path the app is served under (`/app/`, or `/parla/app/`).
    pub fn base_path(&self) -> &str {
        &self.base_path
    }

    /// The app's address with its trailing slash (`https://host/app/`).
    pub fn app_url(&self) -> &str {
        &self.app_url
    }

    /// The path of a hashed asset next to the app.
    pub fn asset_url(&self, name: &str) -> String {
        format!("{}assets/{name}", self.base_path)
    }

    /// The path the OAuth redirect lands on.
    pub fn callback_path(&self) -> String {
        format!("{}callback/", self.base_path)
    }

    /// The address the server sends the browser back to after sign-in.
    pub fn callback_url(&self) -> String {
        format!("{}callback/", self.app_url)
    }

    /// Whether the browser keeps what the user chooses. The demo keeps nothing,
    /// nor reads what a real app on the same origin kept.
    pub fn keeps_choices(&self) -> bool {
        self.mode != Mode::Demo
    }

    /// Whether the GPUI module loads at all (the guest page uses its own).
    pub fn loads_app(&self) -> bool {
        self.mode != Mode::Guest
    }
}
