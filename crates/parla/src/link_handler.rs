//! "Open conversation links in Parla" (`links.open_in_parla`).
//!
//! A provider documents a URL scheme for links into its own app (see
//! `ProviderFactory::link_schemes`). With the setting on, Parla asks the OS to
//! send that scheme to Parla, and remembers which app had it before; with the
//! setting off again, the scheme goes back to that app. A link Parla cannot
//! open is handed to that app too. Nothing is written while the setting stays
//! off.
//!
//! What each platform allows: macOS lets an app become the default handler of
//! a custom scheme through Launch Services, from an installed `.app` (a bare
//! binary has no bundle identifier to register). An https host cannot be
//! claimed by a non-browser app (Universal Links need the domain's
//! cooperation), so web links keep opening in the browser; pasting one into the
//! quick switcher opens it in Parla. Linux needs a desktop entry to register
//! with `xdg-mime`, and Parla is not packaged with one yet; Windows is not
//! supported yet. There the switch shows as unavailable with the reason.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Global};
use settings::SettingsStore;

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

/// The apps that had each scheme before Parla took it (`None`: no app), kept
/// in a small JSON file so turning the switch off in a later run still gives
/// the scheme back.
type Previous = BTreeMap<String, Option<String>>;

fn read_previous(path: &std::path::Path) -> Previous {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_previous(path: &std::path::Path, previous: &Previous) {
    let result = if previous.is_empty() {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        serde_json::to_string_pretty(previous)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(path, text))
    };
    if let Err(e) = result {
        crate::log::warn(&format!("link handlers: could not save state: {e}"));
    }
}

/// Applies `links.open_in_parla` to the OS handlers of the providers' schemes.
pub struct LinkHandlers {
    os: Rc<dyn SchemeHandlers>,
    own: String,
    schemes: Vec<String>,
    state: PathBuf,
    status: LinkHandlerStatus,
}

impl Global for LinkHandlers {}

impl LinkHandlers {
    /// Installs `os` for `schemes`, with Parla known to it as `own`, and
    /// applies the current setting.
    pub fn install(
        cx: &mut App,
        os: Rc<dyn SchemeHandlers>,
        own: String,
        schemes: Vec<String>,
        state: PathBuf,
    ) {
        cx.set_global(Self {
            os,
            own,
            schemes,
            state,
            status: LinkHandlerStatus::Available,
        });
        Self::apply(cx);
    }

    /// Installs a handler that never touches the OS and reports `why`.
    pub fn install_unavailable(
        cx: &mut App,
        os: Rc<dyn SchemeHandlers>,
        why: Unavailable,
        state: PathBuf,
    ) {
        cx.set_global(Self {
            os,
            own: String::new(),
            schemes: Vec::new(),
            state,
            status: LinkHandlerStatus::Unavailable(why),
        });
    }

    /// Installs the real handlers for `schemes` (the registry's providers').
    pub fn install_real(cx: &mut App, schemes: Vec<String>) {
        let state = settings::paths::data_dir().join("link-handlers.json");
        #[cfg(target_os = "macos")]
        {
            let os: Rc<dyn SchemeHandlers> = Rc::new(crate::platform::MacSchemeHandlers);
            match crate::platform::bundle_identifier() {
                Some(own) => Self::install(cx, os, own, schemes, state),
                None => Self::install_unavailable(cx, os, Unavailable::NotBundled, state),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = schemes;
            let why = match LinkHandlerStatus::platform() {
                LinkHandlerStatus::Unavailable(why) => why,
                LinkHandlerStatus::Available => Unavailable::Windows,
            };
            Self::install_unavailable(cx, Rc::new(NoSchemeHandlers), why, state);
        }
    }

    /// What the Settings switch can do: the installed handler's status, or the
    /// platform's when none is installed.
    pub fn status(cx: &App) -> LinkHandlerStatus {
        cx.try_global::<Self>()
            .map(|h| h.status)
            .unwrap_or_else(LinkHandlerStatus::platform)
    }

    /// Re-reads the setting and claims or gives back each scheme whose handler
    /// differs from it. Failures are logged; the next settings change retries.
    pub fn apply(cx: &App) {
        let (Some(this), Some(store)) = (cx.try_global::<Self>(), cx.try_global::<SettingsStore>())
        else {
            return;
        };
        if this.status != LinkHandlerStatus::Available {
            return;
        }
        // An unreadable settings.json leaves defaults in the store: they are
        // not the user's choice, so the OS state stays as it is.
        if store.last_error().is_some() {
            return;
        }
        let want = store.current().links.open_in_parla;
        let mut previous = read_previous(&this.state);
        let before = previous.clone();
        for scheme in &this.schemes {
            // Off, and never claimed: nothing to read or write.
            if !want && !previous.contains_key(scheme) {
                continue;
            }
            let current = match this.os.handler(scheme) {
                Ok(current) => current,
                Err(e) => {
                    crate::log::warn(&format!("link handlers: could not read {scheme}: {e}"));
                    continue;
                }
            };
            let ours = current.as_deref() == Some(this.own.as_str());
            if want && !ours {
                match this.os.set_handler(scheme, &this.own) {
                    Ok(()) => {
                        previous.insert(scheme.clone(), current);
                    }
                    Err(e) => {
                        crate::log::error(&format!("link handlers: could not claim {scheme}: {e}"))
                    }
                }
            } else if !want && let Some(prev) = previous.get(scheme).cloned() {
                // Only give back what Parla still holds; another app that took
                // the scheme meanwhile keeps it. With no app before, macOS has
                // no way to unset a handler, so Parla keeps receiving them.
                if ours && let Some(app) = prev.as_deref() {
                    if let Err(e) = this.os.set_handler(scheme, app) {
                        crate::log::error(&format!(
                            "link handlers: could not restore {scheme}: {e}"
                        ));
                        continue;
                    }
                } else if ours {
                    continue;
                }
                previous.remove(scheme);
            }
        }
        if previous != before {
            write_previous(&this.state, &previous);
        }
    }

    /// Hands `url`, a link in a claimed scheme that Parla could not open, to
    /// the app that had the scheme before. True when it was handed on.
    pub fn forward_unhandled(url: &str, cx: &App) -> bool {
        let Some(this) = cx.try_global::<Self>() else {
            return false;
        };
        let Ok(parsed) = url::Url::parse(url) else {
            return false;
        };
        if !this.schemes.iter().any(|s| s == parsed.scheme()) {
            return false;
        }
        let previous = read_previous(&this.state);
        let Some(Some(app)) = previous.get(parsed.scheme()) else {
            return false;
        };
        if *app == this.own {
            return false;
        }
        match this.os.open_with(url, app) {
            Ok(()) => true,
            Err(e) => {
                crate::log::warn(&format!("link handlers: could not hand on a link: {e}"));
                false
            }
        }
    }
}

/// Handlers for a platform with no way to register (never called there).
#[cfg(not(target_os = "macos"))]
struct NoSchemeHandlers;

#[cfg(not(target_os = "macos"))]
impl SchemeHandlers for NoSchemeHandlers {
    fn handler(&self, _scheme: &str) -> anyhow::Result<Option<String>> {
        Ok(None)
    }
    fn set_handler(&self, _scheme: &str, _app: &str) -> anyhow::Result<()> {
        anyhow::bail!("link_handler_unsupported")
    }
    fn open_with(&self, _url: &str, _app: &str) -> anyhow::Result<()> {
        anyhow::bail!("link_handler_unsupported")
    }
}

/// A recording stand-in for the OS handlers, for tests.
#[derive(Default)]
pub struct FakeSchemeHandlers {
    handlers: RefCell<BTreeMap<String, Option<String>>>,
    sets: RefCell<Vec<(String, String)>>,
    opened: RefCell<Vec<(String, String)>>,
    fail_set: Cell<bool>,
}

impl FakeSchemeHandlers {
    /// The OS sends `scheme` to `app` (or to no app).
    pub fn with(scheme: &str, app: Option<&str>) -> Self {
        let this = Self::default();
        this.set_from_outside(scheme, app);
        this
    }

    /// Another app (or the user) changed the handler.
    pub fn set_from_outside(&self, scheme: &str, app: Option<&str>) {
        self.handlers
            .borrow_mut()
            .insert(scheme.to_string(), app.map(str::to_string));
    }

    pub fn handler_of(&self, scheme: &str) -> Option<String> {
        self.handlers.borrow().get(scheme).cloned().flatten()
    }

    /// Every `set_handler` call that succeeded, as (scheme, app).
    pub fn sets(&self) -> Vec<(String, String)> {
        self.sets.borrow().clone()
    }

    /// Every `open_with` call, as (url, app).
    pub fn opened(&self) -> Vec<(String, String)> {
        self.opened.borrow().clone()
    }

    /// Makes the next `set_handler` fail once.
    pub fn fail_next_set(&self) {
        self.fail_set.set(true);
    }
}

impl SchemeHandlers for FakeSchemeHandlers {
    fn handler(&self, scheme: &str) -> anyhow::Result<Option<String>> {
        Ok(self.handler_of(scheme))
    }

    fn set_handler(&self, scheme: &str, app: &str) -> anyhow::Result<()> {
        if self.fail_set.take() {
            anyhow::bail!("link_handler_set_failed");
        }
        self.sets
            .borrow_mut()
            .push((scheme.to_string(), app.to_string()));
        self.set_from_outside(scheme, Some(app));
        Ok(())
    }

    fn open_with(&self, url: &str, app: &str) -> anyhow::Result<()> {
        self.opened
            .borrow_mut()
            .push((url.to_string(), app.to_string()));
        Ok(())
    }
}
