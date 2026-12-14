//! Web pages of plugins (`parla:client-plugin/web`): the app side.
//!
//! The pure parts live here and build everywhere: whether the app has an
//! embedded web view, the navigation policy, and the per-plugin data store.
//! The native surface (a child web view of the window) is macOS only, like
//! the desktop web sign-in; elsewhere `web.available` is false and the host
//! answers `unsupported`.
//!
//! A page may only go where the plugin's `web` grant says. Any other
//! navigation or new-window request is denied in the view; an https one goes
//! to the system browser when the plugin may open it with `ui.open-url`
//! (the same host rule as the plugin's buttons), else it is dropped.

use client_plugin_host::manifest::Manifest;
use url::Url;

use crate::ui::OpenUrlHosts;

/// Whether this build has an embedded web view for plugin pages.
pub const fn web_available() -> bool {
    cfg!(target_os = "macos")
}

/// The plugin's persistent web data store: a stable 16-byte id derived from
/// the plugin id (FNV-1a, 128 bit), so the same plugin always finds its
/// cookies and storage and no two plugins share them.
pub fn data_store_id(plugin: &str) -> [u8; 16] {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    for byte in b"parla-plugin-web:".iter().chain(plugin.as_bytes()) {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash.to_be_bytes()
}

/// Where a page keeps its cookies and storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataStore {
    /// The plugin's own persistent store (macOS 14 and later).
    Persistent([u8; 16]),
    /// Nothing is kept: the store lives and dies with the view.
    Incognito,
}

/// The store for `plugin` on macOS `major` (`None` when unknown). Before 14
/// WebKit has no named stores and would share the default one with the app,
/// so the page is private instead.
pub fn data_store(plugin: &str, major: Option<u32>) -> DataStore {
    match major {
        Some(major) if major >= 14 => DataStore::Persistent(data_store_id(plugin)),
        _ => DataStore::Incognito,
    }
}

/// The major version in `sw_vers -productVersion` output (`14.5`, `26.0.1`).
pub fn parse_major(output: &str) -> Option<u32> {
    output.trim().split('.').next()?.parse().ok()
}

/// The hosts of the plugin's `web` grant, as the navigation policy matches
/// them: `*.name` is the parent `name` (any subdomain passes).
pub fn grant_hosts(manifest: &Manifest) -> Vec<String> {
    manifest
        .capabilities
        .web
        .iter()
        .map(|host| {
            let host = host.as_str();
            host.strip_prefix("*.").unwrap_or(host).to_ascii_lowercase()
        })
        .collect()
}

/// What to do with a navigation or new-window request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// Load it in the view.
    Load,
    /// Deny it in the view and hand it to the system browser.
    Browser(Url),
    /// Deny it and do nothing else.
    Drop,
}

/// The rule for one plugin's page.
#[derive(Clone, Debug)]
pub struct NavPolicy {
    hosts: Vec<String>,
    open: OpenUrlHosts,
}

impl NavPolicy {
    pub fn new(hosts: Vec<String>, open: OpenUrlHosts) -> Self {
        Self { hosts, open }
    }

    pub fn of_manifest(manifest: &Manifest) -> Self {
        Self::new(grant_hosts(manifest), OpenUrlHosts::from_manifest(manifest))
    }

    /// The rule for `plugin`: from its installed manifest, else from the
    /// catalog's; a plugin with neither loads and opens nothing.
    pub fn of_plugin(plugin: &str, cx: &gpui::App) -> Self {
        cx.try_global::<crate::PluginManager>()
            .and_then(|manager| manager.installed_manifest(plugin))
            .map(|manifest| Self::of_manifest(&manifest))
            .or_else(|| crate::official::manifest(plugin).map(|m| Self::of_manifest(&m)))
            .unwrap_or_else(|| Self::new(Vec::new(), OpenUrlHosts::default()))
    }

    /// Decides one navigation: https on a granted host (or a subdomain of
    /// one) loads; an empty `about:blank` frame loads; anything else leaves
    /// the view, to the browser only when `ui.open-url` would allow it.
    pub fn route(&self, url: &Url) -> Route {
        let hosts: Vec<&str> = self.hosts.iter().map(String::as_str).collect();
        if web_view::https_host_allowed(url, &hosts) || url.as_str() == "about:blank" {
            return Route::Load;
        }
        match self.open.check(url.as_str()) {
            Ok(()) => Route::Browser(url.clone()),
            Err(_) => Route::Drop,
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{factory, remove_data_store};

/// Off macOS there is no surface: the factory never makes one.
#[cfg(not(target_os = "macos"))]
pub fn factory(_plugin: &str, _policy: NavPolicy) -> components::plugin_web::WebFactory {
    std::rc::Rc::new(|_, _, _| None)
}

/// Off macOS there is no data store to remove.
#[cfg(not(target_os = "macos"))]
pub fn remove_data_store(_plugin: &str) {}

#[cfg(target_os = "macos")]
mod mac {
    use std::rc::Rc;
    use std::sync::OnceLock;

    use components::plugin_web::{WebFactory, WebSurface};
    use gpui::{Bounds, Pixels};
    use web_view::{ChildWebView, open_external};

    use super::{DataStore, NavPolicy, Route, data_store, data_store_id, parse_major};

    /// The macOS major version, read once.
    fn macos_major() -> Option<u32> {
        static MAJOR: OnceLock<Option<u32>> = OnceLock::new();
        *MAJOR.get_or_init(|| {
            let out = std::process::Command::new("sw_vers")
                .arg("-productVersion")
                .output()
                .ok()?;
            parse_major(&String::from_utf8_lossy(&out.stdout))
        })
    }

    struct Surface(ChildWebView);

    impl WebSurface for Surface {
        fn set_bounds(&self, bounds: Bounds<Pixels>) {
            let rect = web_view::Bounds::new(
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            );
            if let Err(e) = self.0.set_bounds(rect) {
                app_core::log::warn(&format!("plugin web: set bounds failed: {e}"));
            }
        }

        fn set_visible(&self, visible: bool) {
            if let Err(e) = self.0.set_visible(visible) {
                app_core::log::warn(&format!("plugin web: set visible failed: {e}"));
            }
        }

        fn load_url(&self, url: &str) {
            if let Err(e) = self.0.load_url(url) {
                app_core::log::warn(&format!("plugin web: load failed: {e}"));
            }
        }
    }

    /// The factory of `plugin`'s pages: a child web view with a data store of
    /// its own, no script bridge, no initialization scripts, downloads and
    /// capture denied, and `policy` on every navigation.
    pub fn factory(plugin: &str, policy: NavPolicy) -> WebFactory {
        let store = data_store(plugin, macos_major());
        let policy = Rc::new(policy);
        Rc::new(move |url, window, _cx| {
            let nav = policy.clone();
            let new_window = policy.clone();
            let mut builder = ChildWebView::builder(url)
                .locked_down(true)
                .navigation_handler(move |target| match nav.route(target) {
                    Route::Load => true,
                    Route::Browser(url) => {
                        open_external(&url);
                        false
                    }
                    Route::Drop => false,
                })
                .new_window_handler(move |target| {
                    if let Route::Browser(url) = new_window.route(target) {
                        open_external(&url);
                    }
                });
            builder = match store {
                DataStore::Persistent(id) => builder.data_store_identifier(id),
                DataStore::Incognito => builder.incognito(true),
            };
            match builder.build_as_child(&*window) {
                Ok(view) => Some(Box::new(Surface(view)) as Box<dyn WebSurface>),
                Err(e) => {
                    app_core::log::warn(&format!("plugin web: no web view: {e}"));
                    None
                }
            }
        })
    }

    /// Removes `plugin`'s persistent data store (the plugin was uninstalled).
    /// Its views are closed first; on macOS before 14 there is none.
    pub fn remove_data_store(plugin: &str) {
        if macos_major().is_some_and(|major| major >= 14) {
            web_view::remove_data_store(data_store_id(plugin), |_| {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(hosts: &[&str], open: &[&str]) -> NavPolicy {
        let manifest = client_plugin_host::manifest::parse(
            &format!(
                "id = \"web-test\"\nname = \"P\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\
                 [capabilities]\nweb = [{}]\nnetwork = [{}]\n",
                hosts
                    .iter()
                    .map(|h| format!("\"{h}\""))
                    .collect::<Vec<_>>()
                    .join(","),
                open.iter()
                    .map(|h| format!("\"{h}\""))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            client_plugin_host::manifest::ManifestSource::Package,
        )
        .expect("a valid manifest");
        NavPolicy::of_manifest(&manifest)
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn web_is_available_on_macos_only() {
        assert_eq!(web_available(), cfg!(target_os = "macos"));
    }

    #[test]
    fn the_data_store_id_is_stable_and_distinct_per_plugin() {
        assert_eq!(data_store_id("board"), data_store_id("board"));
        assert_ne!(data_store_id("board"), data_store_id("board2"));
        assert_ne!(data_store_id("a"), data_store_id("b"));
    }

    #[test]
    fn the_store_is_persistent_from_macos_14_and_private_before() {
        let id = data_store_id("board");
        assert_eq!(data_store("board", Some(14)), DataStore::Persistent(id));
        assert_eq!(data_store("board", Some(26)), DataStore::Persistent(id));
        assert_eq!(data_store("board", Some(13)), DataStore::Incognito);
        assert_eq!(data_store("board", None), DataStore::Incognito);
    }

    #[test]
    fn the_macos_major_is_read_from_sw_vers_output() {
        assert_eq!(parse_major("14.5\n"), Some(14));
        assert_eq!(parse_major("26.0.1"), Some(26));
        assert_eq!(parse_major(""), None);
        assert_eq!(parse_major("x.1"), None);
    }

    #[test]
    fn a_wildcard_grant_becomes_its_parent_host() {
        let p = policy(&["*.example.test", "cdn.test"], &[]);
        assert_eq!(p.hosts, vec!["example.test", "cdn.test"]);
    }

    #[test]
    fn granted_https_hosts_and_their_subdomains_load() {
        let p = policy(&["example.test"], &[]);
        assert_eq!(p.route(&url("https://example.test/a")), Route::Load);
        assert_eq!(p.route(&url("https://app.example.test/a")), Route::Load);
        assert_eq!(p.route(&url("about:blank")), Route::Load);
    }

    #[test]
    fn anything_else_leaves_the_view() {
        let p = policy(&["example.test"], &["docs.test"]);
        // Plain http on a granted host is not loaded and cannot be opened.
        assert_eq!(p.route(&url("http://example.test/")), Route::Drop);
        // A lookalike host is not a subdomain.
        assert_eq!(p.route(&url("https://evilexample.test/")), Route::Drop);
        // An https host the plugin may open goes to the browser.
        let docs = url("https://docs.test/x");
        assert_eq!(p.route(&docs), Route::Browser(docs.clone()));
        // Other schemes are dropped.
        assert_eq!(p.route(&url("file:///etc/hosts")), Route::Drop);
        assert_eq!(p.route(&url("javascript:alert(1)")), Route::Drop);
    }

    #[test]
    fn no_grant_loads_nothing() {
        let p = NavPolicy::new(Vec::new(), OpenUrlHosts::default());
        assert_eq!(p.route(&url("https://example.test/")), Route::Drop);
    }
}
