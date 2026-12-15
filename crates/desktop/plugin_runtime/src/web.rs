//! Web pages of plugins (`parla:client-plugin/web`): the app side.
//!
//! The pure parts live here and build everywhere: whether the app has an
//! embedded web view, the navigation policy, and the per-plugin data store.
//! The native surface (a child web view of the window) is macOS only, like
//! the desktop web sign-in; elsewhere `web.available` is false and the host
//! answers `unsupported`.
//!
//! A page may only go where the plugin's accepted `web` grant says, by the
//! very rule the host applies to a `web` call ([`Grant::web_url_allowed`]).
//! A navigation to anywhere else is denied in the view and never leaves the
//! app. Only a new-window request (WebKit raises it for a user gesture) may
//! reach the system browser: when the page is on a granted host, or the
//! plugin may open the link with `ui.open-url` (the same host rule as the
//! plugin's buttons); otherwise it is dropped.

use std::sync::Arc;

use client_plugin_host::caps::Grant;
use url::Url;

use crate::ui::OpenUrlHosts;

/// Whether this build has an embedded web view for plugin pages.
pub const fn web_available() -> bool {
    cfg!(target_os = "macos")
}

/// Who a plugin's data belongs to besides its id: where it was installed
/// from and who wrote it, as the install row keeps them (`plugins.source`,
/// `plugins.authors`). A reinstall from another source or by another author
/// is a different owner, so it never finds the earlier data.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginOwner {
    pub source: String,
    pub authors: String,
}

/// The install row's `source` of a plugin from the registry
/// (`InstallSource::Registry.as_row()`).
const REGISTRY_SOURCE: &str = "registry";

/// The first bytes of every plugin data store id: the sweep removes only
/// stores that carry it.
const STORE_TAG: [u8; 4] = *b"plw1";

/// The plugin's persistent web data store: a stable 16-byte id, a tag and 96
/// bits of FNV-1a (128 bit) over the plugin id, source and (but for a registry
/// plugin) authors, so the same plugin from the same source and author always finds its cookies and
/// storage and nothing else does.
pub fn data_store_id(plugin: &str, owner: &PluginOwner) -> [u8; 16] {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    // A separator no field holds keeps `a|bc` and `ab|c` apart.
    // The registry vouches for its ids, so a registry plugin keeps its data
    // when its authors change (the installer's `same_owner` rule); a file's
    // authors are self-declared and part of who owns the data.
    let authors = if owner.source == REGISTRY_SOURCE {
        ""
    } else {
        owner.authors.as_str()
    };
    let parts = [plugin, &owner.source, authors];
    let bytes = b"parla-plugin-web:"
        .iter()
        .copied()
        .chain(parts.iter().flat_map(|p| p.bytes().chain([0u8])));
    for byte in bytes {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    let mut id = [0u8; 16];
    id[..4].copy_from_slice(&STORE_TAG);
    id[4..].copy_from_slice(&hash.to_be_bytes()[..12]);
    id
}

/// Whether `id` is a plugin data store (made by [`data_store_id`]).
pub fn is_plugin_store(id: &[u8; 16]) -> bool {
    id[..4] == STORE_TAG
}

/// The plugin stores WebKit holds (`found`) that no installed plugin owns
/// (`keep`): what the startup sweep removes. Stores that are not plugin
/// stores are never listed.
pub fn orphaned_stores(found: &[[u8; 16]], keep: &[[u8; 16]]) -> Vec<[u8; 16]> {
    found
        .iter()
        .filter(|id| is_plugin_store(id) && !keep.contains(id))
        .copied()
        .collect()
}

/// What WebKit may be asked about plugin data stores this session. WebKit is
/// not touched until a plugin page made its first web view: before that the
/// store calls fault, and a user with no web plugin never loads WebKit.
#[derive(Debug, Default)]
pub struct StoreSession {
    /// A web view was created this session.
    view_made: bool,
    /// The stores the installed plugins own, read at the first load; the
    /// sweep waits here for the first web view. `None`: nothing to sweep.
    pending: Option<Vec<[u8; 16]>>,
    /// The stores views were made with this session: never swept.
    in_use: Vec<[u8; 16]>,
}

impl StoreSession {
    /// The installed plugins' stores are known. Returns the keep list to
    /// sweep with now when a web view already exists, else holds it.
    pub fn installed(&mut self, keep: Vec<[u8; 16]>) -> Option<Vec<[u8; 16]>> {
        if self.view_made {
            Some(self.with_in_use(keep))
        } else {
            self.pending = Some(keep);
            None
        }
    }

    /// A web view was created (with `store` when it is a persistent one).
    /// Returns the keep list to sweep with, once, after the session's first
    /// view.
    pub fn view_created(&mut self, store: Option<[u8; 16]>) -> Option<Vec<[u8; 16]>> {
        if let Some(id) = store.filter(|id| !self.in_use.contains(id)) {
            self.in_use.push(id);
        }
        self.view_made = true;
        let keep = self.pending.take()?;
        Some(self.with_in_use(keep))
    }

    /// Whether an uninstall may remove its store now: only when WebKit is
    /// already in use. Otherwise the next session's sweep removes it (it has
    /// no install row any more).
    pub fn remove_now(&self) -> bool {
        self.view_made
    }

    fn with_in_use(&self, mut keep: Vec<[u8; 16]>) -> Vec<[u8; 16]> {
        keep.extend(self.in_use.iter().copied());
        keep
    }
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
/// and a plugin that is not installed has no owner to keep data for: both
/// are private instead.
pub fn data_store(plugin: &str, owner: Option<&PluginOwner>, major: Option<u32>) -> DataStore {
    match (owner, major) {
        (Some(owner), Some(major)) if major >= 14 => {
            DataStore::Persistent(data_store_id(plugin, owner))
        }
        _ => DataStore::Incognito,
    }
}

/// What to do with a navigation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Load it in the view.
    Load,
    /// Deny it. It never leaves the app.
    Deny,
}

/// The rule for one plugin's page.
#[derive(Clone, Debug)]
pub struct NavPolicy {
    /// The accepted grant: what the host checks a `web` call against.
    grant: Option<Arc<Grant>>,
    open: OpenUrlHosts,
}

impl NavPolicy {
    pub fn new(grant: Option<Arc<Grant>>, open: OpenUrlHosts) -> Self {
        Self { grant, open }
    }

    /// The rule for `plugin`: the grant the user accepted for its installed
    /// package, and the hosts its `ui.open-url` may open. A plugin that is
    /// not installed loads and opens nothing.
    pub fn of_plugin(plugin: &str, cx: &gpui::App) -> Self {
        let grant = cx
            .try_global::<crate::PluginManager>()
            .and_then(|manager| manager.installed_grant(plugin));
        Self::new(grant, OpenUrlHosts::of_plugin(plugin, cx))
    }

    /// Decides one navigation: an empty `about:blank` frame, or a page the
    /// host would let the plugin open (`web_url_allowed`), loads. Anything
    /// else is denied; it is not handed to the browser from here.
    pub fn route(&self, url: &Url) -> Route {
        if url.as_str() == "about:blank"
            || self.grant.as_ref().is_some_and(|g| g.web_url_allowed(url))
        {
            Route::Load
        } else {
            Route::Deny
        }
    }

    /// What a new-window request (a user gesture) opens in the system
    /// browser: a page on a granted host, or a link `ui.open-url` would
    /// allow. `None` drops it.
    pub fn new_window(&self, url: &Url) -> Option<Url> {
        let granted = self.grant.as_ref().is_some_and(|g| g.web_url_allowed(url));
        (granted || self.open.check(url.as_str()).is_ok()).then(|| url.clone())
    }
}

/// The owner of the installed `plugin`'s data, from the install row; `None`
/// for a plugin that is not installed.
pub fn store_owner_of(plugin: &str, cx: &gpui::App) -> Option<PluginOwner> {
    cx.try_global::<crate::PluginManager>()
        .and_then(|manager| manager.installed_owner(plugin))
}

#[cfg(target_os = "macos")]
pub use mac::{factory, remove_data_store, sweep_orphans};

/// Off macOS there is no surface: the factory never makes one.
#[cfg(not(target_os = "macos"))]
pub fn factory(
    _plugin: &str,
    _owner: Option<PluginOwner>,
    _policy: NavPolicy,
) -> components::plugin_web::WebFactory {
    std::rc::Rc::new(|_, _, _| None)
}

/// Off macOS there is no data store to remove.
#[cfg(not(target_os = "macos"))]
pub fn remove_data_store(_id: [u8; 16]) {}

/// Off macOS there is no data store to sweep.
#[cfg(not(target_os = "macos"))]
pub fn sweep_orphans(_keep: Vec<[u8; 16]>) {}

#[cfg(target_os = "macos")]
mod mac {
    use std::rc::Rc;
    use std::sync::OnceLock;

    use components::plugin_web::{WebFactory, WebSurface};
    use gpui::{Bounds, Pixels};
    use web_view::{ChildWebView, open_external};

    use super::{
        DataStore, NavPolicy, PluginOwner, Route, StoreSession, data_store, orphaned_stores,
    };

    thread_local! {
        /// What WebKit was asked this session; the main thread only.
        static SESSION: std::cell::RefCell<StoreSession> =
            std::cell::RefCell::new(StoreSession::default());
    }

    /// The macOS major version, read once from the process info.
    fn macos_major() -> Option<u32> {
        static MAJOR: OnceLock<Option<u32>> = OnceLock::new();
        *MAJOR.get_or_init(|| {
            use objc2_foundation::NSProcessInfo;
            let v = NSProcessInfo::processInfo().operatingSystemVersion();
            u32::try_from(v.majorVersion).ok()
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
    /// capture denied, and `policy` on every navigation. A navigation is
    /// loaded or denied, nothing more; only a new-window request, which
    /// WebKit raises for a user gesture, may reach the browser.
    pub fn factory(plugin: &str, owner: Option<PluginOwner>, policy: NavPolicy) -> WebFactory {
        let store = data_store(plugin, owner.as_ref(), macos_major());
        let policy = Rc::new(policy);
        Rc::new(move |url, window, _cx| {
            let nav = policy.clone();
            let new_window = policy.clone();
            let mut builder = ChildWebView::builder(url)
                .locked_down(true)
                .navigation_handler(move |target| nav.route(target) == Route::Load)
                .new_window_handler(move |target| {
                    if let Some(url) = new_window.new_window(target) {
                        open_external(&url);
                    }
                });
            builder = match store {
                DataStore::Persistent(id) => builder.data_store_identifier(id),
                DataStore::Incognito => builder.incognito(true),
            };
            match builder.build_as_child(&*window) {
                Ok(view) => {
                    // WebKit is up now: the session's first sweep may run.
                    let persistent = match store {
                        DataStore::Persistent(id) => Some(id),
                        DataStore::Incognito => None,
                    };
                    let sweep = SESSION.with(|s| s.borrow_mut().view_created(persistent));
                    if let Some(keep) = sweep {
                        sweep_now(keep);
                    }
                    Some(Box::new(Surface(view)) as Box<dyn WebSurface>)
                }
                Err(e) => {
                    app_core::log::warn(&format!("plugin web: no web view: {e}"));
                    None
                }
            }
        })
    }

    /// Removes the persistent data store `id` (its plugin was uninstalled).
    /// Its views are closed first; on macOS before 14 there is none. A
    /// failure is logged (the store id and WebKit's error, no page data) and
    /// the next start's sweep tries again.
    pub fn remove_data_store(id: [u8; 16]) {
        // No web view yet: WebKit is not loaded and is not touched. The
        // next session's sweep removes the store (no install row owns it).
        if SESSION.with(|s| !s.borrow().remove_now()) {
            return;
        }
        remove_store(id);
    }

    fn remove_store(id: [u8; 16]) {
        if macos_major().is_some_and(|major| major >= 14) {
            web_view::remove_data_store(id, |result| {
                if let Err(e) = result {
                    app_core::log::warn(&format!("plugin web: data store not removed: {e}"));
                }
            });
        }
    }

    /// The session's sweep of plugin data stores no installed plugin owns (an
    /// uninstall whose removal failed or was left, a plugin removed by hand).
    /// `keep` is read at the first load; the sweep itself waits for the first
    /// web view of the session (WebKit is never loaded for it), runs once,
    /// and is the retry of [`remove_data_store`], so nothing is timed.
    pub fn sweep_orphans(keep: Vec<[u8; 16]>) {
        if let Some(keep) = SESSION.with(|s| s.borrow_mut().installed(keep)) {
            sweep_now(keep);
        }
    }

    fn sweep_now(keep: Vec<[u8; 16]>) {
        if !macos_major().is_some_and(|major| major >= 14) {
            return;
        }
        let listed = web_view::fetch_data_store_identifiers(move |found| {
            for id in orphaned_stores(&found, &keep) {
                remove_store(id);
            }
        });
        if let Err(e) = listed {
            app_core::log::warn(&format!("plugin web: data stores not listed: {e}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use client_plugin_host::manifest::WebHost;

    fn owner(source: &str, authors: &str) -> PluginOwner {
        PluginOwner {
            source: source.to_owned(),
            authors: authors.to_owned(),
        }
    }

    fn grant(hosts: &[&str]) -> Arc<Grant> {
        let mut g = Grant::default();
        for h in hosts {
            g.web.insert(WebHost::parse(h).unwrap());
        }
        Arc::new(g)
    }

    fn open_hosts(open: &[&str]) -> OpenUrlHosts {
        let manifest = client_plugin_host::manifest::parse(
            &format!(
                "id = \"web-test\"\nname = \"P\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\
                 [capabilities]\nnetwork = [{}]\n",
                open.iter()
                    .map(|h| format!("\"{h}\""))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            client_plugin_host::manifest::ManifestSource::Package,
        )
        .expect("a valid manifest");
        OpenUrlHosts::from_manifest(&manifest)
    }

    fn policy(hosts: &[&str], open: &[&str]) -> NavPolicy {
        NavPolicy::new(Some(grant(hosts)), open_hosts(open))
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn web_is_available_on_macos_only() {
        assert_eq!(web_available(), cfg!(target_os = "macos"));
    }

    #[test]
    fn the_data_store_id_is_stable_for_the_same_plugin_source_and_author() {
        let o = owner("registry", "A");
        assert_eq!(data_store_id("board", &o), data_store_id("board", &o));
        assert!(is_plugin_store(&data_store_id("board", &o)));
    }

    #[test]
    fn the_data_store_id_differs_by_plugin_source_and_author() {
        let o = owner("registry", "A");
        let id = data_store_id("board", &o);
        assert_ne!(id, data_store_id("board2", &o));
        assert_ne!(id, data_store_id("board", &owner("file", "A")));
        // Field boundaries count: moving a byte between fields changes it.
        assert_ne!(
            data_store_id("ab", &owner("c", "")),
            data_store_id("a", &owner("bc", ""))
        );
    }

    #[test]
    fn a_registry_plugin_keeps_its_store_when_its_authors_change() {
        assert_eq!(
            data_store_id("board", &owner("registry", "A")),
            data_store_id("board", &owner("registry", "B"))
        );
        assert_eq!(
            data_store_id("board", &owner("registry", "A")),
            data_store_id("board", &owner("registry", ""))
        );
    }

    #[test]
    fn a_file_plugin_gets_another_store_when_its_authors_change() {
        assert_ne!(
            data_store_id("board", &owner("file", "A")),
            data_store_id("board", &owner("file", "B"))
        );
    }

    #[test]
    fn nothing_is_swept_or_removed_before_the_first_web_view() {
        let a = [1u8; 16];
        let b = [2u8; 16];
        let mut s = StoreSession::default();
        assert!(
            !s.remove_now(),
            "no web view yet: leave it to the next sweep"
        );
        assert_eq!(s.installed(vec![a]), None, "the sweep waits");
        assert_eq!(
            s.view_created(Some(b)),
            Some(vec![a, b]),
            "swept once, after the first view, sparing the store in use"
        );
        assert!(s.remove_now());
        assert_eq!(s.view_created(Some(b)), None, "only once");
        assert_eq!(
            s.installed(vec![a]),
            Some(vec![a, b]),
            "a later list sweeps at once"
        );
    }

    #[test]
    fn a_view_without_a_pending_list_sweeps_nothing() {
        let mut s = StoreSession::default();
        assert_eq!(s.view_created(None), None);
        assert!(s.remove_now());
    }

    #[test]
    fn the_store_is_persistent_from_macos_14_with_an_owner_and_private_otherwise() {
        let o = owner("registry", "A");
        let id = data_store_id("board", &o);
        assert_eq!(
            data_store("board", Some(&o), Some(14)),
            DataStore::Persistent(id)
        );
        assert_eq!(
            data_store("board", Some(&o), Some(26)),
            DataStore::Persistent(id)
        );
        assert_eq!(
            data_store("board", Some(&o), Some(13)),
            DataStore::Incognito
        );
        assert_eq!(data_store("board", Some(&o), None), DataStore::Incognito);
        assert_eq!(data_store("board", None, Some(26)), DataStore::Incognito);
    }

    #[test]
    fn the_sweep_removes_only_plugin_stores_no_installed_plugin_owns() {
        let a = data_store_id("a", &owner("registry", "X"));
        let b = data_store_id("b", &owner("registry", "X"));
        let c = data_store_id("c", &owner("file", "Y"));
        let foreign = [7u8; 16];
        assert_eq!(
            orphaned_stores(&[a, b, c, foreign], &[a, c]),
            vec![b],
            "installed stay, a foreign store is never touched"
        );
        assert!(orphaned_stores(&[a, b], &[a, b]).is_empty());
        assert!(orphaned_stores(&[], &[a]).is_empty());
        // Nothing installed: every plugin store is an orphan.
        assert_eq!(orphaned_stores(&[a, foreign, c], &[]), vec![a, c]);
    }

    #[test]
    fn an_exact_grant_loads_that_host_only() {
        let p = policy(&["example.test"], &[]);
        assert_eq!(p.route(&url("https://example.test/a")), Route::Load);
        assert_eq!(p.route(&url("https://EXAMPLE.test./a")), Route::Load);
        assert_eq!(p.route(&url("https://app.example.test/a")), Route::Deny);
        assert_eq!(p.route(&url("about:blank")), Route::Load);
    }

    #[test]
    fn a_wildcard_grant_loads_subdomains_but_not_the_apex() {
        let p = policy(&["*.example.test"], &[]);
        assert_eq!(p.route(&url("https://app.example.test/")), Route::Load);
        assert_eq!(p.route(&url("https://a.b.example.test/")), Route::Load);
        assert_eq!(p.route(&url("https://example.test/")), Route::Deny);
    }

    #[test]
    fn a_port_user_info_or_plain_http_is_denied_on_a_granted_host() {
        let p = policy(&["example.test"], &[]);
        for bad in [
            "https://example.test:8443/",
            "https://user@example.test/",
            "https://user:pw@example.test/",
            "http://example.test/",
            "https://127.0.0.1/",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "https://evilexample.test/",
        ] {
            assert_eq!(p.route(&url(bad)), Route::Deny, "{bad}");
        }
        assert_eq!(p.route(&url("https://example.test:443/")), Route::Load);
    }

    #[test]
    fn navigation_matches_the_host_check_on_a_table() {
        let g = grant(&["example.test", "*.cdn.test"]);
        let p = NavPolicy::new(Some(g.clone()), OpenUrlHosts::default());
        for raw in [
            "https://example.test/",
            "https://www.example.test/",
            "https://cdn.test/",
            "https://a.cdn.test/",
            "https://a.b.cdn.test:444/",
            "https://u@a.cdn.test/",
            "http://a.cdn.test/",
            "https://other.test/",
        ] {
            let u = url(raw);
            assert_eq!(p.route(&u) == Route::Load, g.web_url_allowed(&u), "{raw}");
        }
    }

    #[test]
    fn no_grant_loads_nothing_but_the_blank_frame() {
        let p = NavPolicy::new(None, OpenUrlHosts::default());
        assert_eq!(p.route(&url("https://example.test/")), Route::Deny);
        assert_eq!(p.route(&url("about:blank")), Route::Load);
        assert_eq!(p.new_window(&url("https://example.test/")), None);
    }

    #[test]
    fn a_navigation_never_goes_to_the_browser() {
        // An https host the plugin may open with `ui.open-url`, but not load:
        // a navigation to it is denied outright, not routed out.
        let p = policy(&["example.test"], &["docs.test"]);
        assert_eq!(p.route(&url("https://docs.test/x")), Route::Deny);
    }

    #[test]
    fn a_new_window_goes_to_the_browser_for_a_granted_or_open_url_host_only() {
        let p = policy(&["example.test"], &["docs.test"]);
        let granted = url("https://example.test/x");
        let docs = url("https://docs.test/x");
        assert_eq!(p.new_window(&granted), Some(granted.clone()));
        assert_eq!(p.new_window(&docs), Some(docs.clone()));
        for dropped in [
            "https://evil.test/",
            "http://example.test/",
            "https://example.test:8443/",
            "https://user@docs.test/",
            "file:///etc/hosts",
            "javascript:alert(1)",
        ] {
            assert_eq!(p.new_window(&url(dropped)), None, "{dropped}");
        }
    }
}
