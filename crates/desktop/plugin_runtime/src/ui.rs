//! The app side of `parla:client-plugin/ui` (spec 9.10).
//!
//! Guest calls run off the UI thread; every UI request is carried to the main
//! thread through one unbounded channel and answered through a oneshot. The
//! [`PluginUi`] entity owns the panels and the refresh timers; the root view
//! shows the open panel in its right column.

use client_plugin_host::backend::{
    ApiError, ToastKind as PluginToastKind, UiReply, UiRequest, WebPage, WebRequest, WebWindow,
};
use client_plugin_host::caps::{UrlPattern, host_matches};
use client_plugin_host::manifest::Manifest;
use client_plugin_view::{NodeKind, ViewId, ViewTree};
use components::plugin_images::PluginPicture;
use components::plugin_panel::{PluginPanel, PluginPanelEvent};
use components::plugin_slash::{NoteOp, PluginNotes};
use components::plugin_web::WebBody;
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, SharedString};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use url::{Host, Url};

use super::official;

/// One host-wide counter, so a panel and a rendered link never get the same
/// `<plugin>:<n>` id.
static NEXT_VIEW: AtomicU64 = AtomicU64::new(1);

/// Allocates the host-owned id the guest uses for a view it opens or renders.
pub fn next_view_id(plugin: &str) -> ViewId {
    format!("{}:{}", plugin, NEXT_VIEW.fetch_add(1, Ordering::Relaxed))
}

/// One plugin's stop generation: bumped each time the plugin stops (disabled,
/// uninstalled, crashed, regranted, reloaded, replaced). Every instance
/// carries a [`StopGuard`] of the generation it was made in, so what a stopped
/// instance still has in flight (a panel to open, a write already approved)
/// is refused afterwards. A re-enabled plugin gets a fresh instance, hence a
/// fresh guard.
#[derive(Clone, Debug, Default)]
pub struct StopGen(Arc<AtomicU64>);

impl StopGen {
    /// The plugin stopped: every earlier guard is stale from now on.
    pub fn bump(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    /// A guard for the generation now running.
    pub fn guard(&self) -> StopGuard {
        StopGuard {
            cell: self.0.clone(),
            seen: self.0.load(Ordering::SeqCst),
        }
    }
}

/// The generation an instance was made in; see [`StopGen`].
#[derive(Clone, Debug, Default)]
pub struct StopGuard {
    cell: Arc<AtomicU64>,
    seen: u64,
}

impl StopGuard {
    /// Whether the plugin has not stopped since this guard was made.
    pub fn is_live(&self) -> bool {
        self.cell.load(Ordering::SeqCst) == self.seen
    }

    /// `Ok` while live, else the refusal a stale call gets.
    pub fn check(&self) -> Result<(), ApiError> {
        if self.is_live() {
            Ok(())
        } else {
            Err(ApiError::Cancelled)
        }
    }
}

/// How a plugin's `ui` call reaches the app. The manager gives one to every
/// backend; the real one hops to the UI thread, tests script it.
pub trait UiSink: Send + Sync {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>>;

    /// [`Self::call`] for an instance with a stop `guard`: the app checks it
    /// again on the UI thread, where a stop is applied, so a call that raced
    /// a stop opens nothing. The default ignores the guard.
    fn call_guarded(
        &self,
        plugin: &str,
        request: UiRequest,
        _guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        self.call(plugin, request)
    }

    /// Keeps the decoded picture `key` of `view` (`ui.set-image`) and draws
    /// the view again. The bytes were decoded before this call, off the UI
    /// thread. The default refuses: there is no view to show it in.
    fn set_image(
        &self,
        _plugin: &str,
        _view: ViewId,
        _key: String,
        _picture: PluginPicture,
        _guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// A write `plugin` ran through `exec` succeeded (a comment was posted,
    /// a review submitted): what the app cached from it is stale. The app
    /// drops the plugin's link previews; the default does nothing.
    fn wrote(&self, _plugin: &str) {}

    /// A host call of `plugin` was refused (`what` is `network: <host>`):
    /// the app shows the permission toast. The default does nothing.
    fn denied(&self, _plugin: &str, _what: &str) {}

    /// `plugin` stopped (disabled, uninstalled, crashed, regranted,
    /// replaced): the app closes its panels in every window and declines its
    /// pending write prompts. The default does nothing.
    fn stopped(&self, _plugin: &str) {}

    /// `plugin`'s instance was rebuilt for a settings change: the app closes
    /// its panels (the new instance does not know them) and declines the
    /// write prompts of the old instance. The default does nothing.
    fn reloaded(&self, _plugin: &str) {}

    /// Carries out one checked `web` call (see [`WebRequest`]). The default
    /// refuses: there is no web view.
    fn web(
        &self,
        _plugin: &str,
        _request: WebRequest,
        _guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// `plugin` was uninstalled (after [`Self::stopped`]): the app removes
    /// the web data store `store` it kept for it (`None` when it is not
    /// known; the startup sweep finds it). The default does nothing.
    fn uninstalled(&self, _plugin: &str, _store: Option<[u8; 16]>) {}

    /// The installed plugins were read at start: `stores` are the web data
    /// stores of all of them, and the app removes any other plugin store
    /// left behind. The default does nothing.
    fn installed_stores(&self, _stores: Vec<[u8; 16]>) {}

    /// The manager queued a pin notice (an automatic install could not keep
    /// a plugin's pin): the app shows the pending ones as toasts, whichever
    /// operation ran. The default does nothing.
    fn pin_notices(&self) {}
}

/// The hosts a plugin may open from a button: the hosts of its renderer
/// patterns and of its `network` grant, exactly as the manifest declares
/// them. Built once from the installed manifest when the backend is made.
#[derive(Clone, Debug, Default)]
pub struct OpenUrlHosts(Arc<[String]>);

impl OpenUrlHosts {
    pub fn from_manifest(manifest: &Manifest) -> Self {
        let mut hosts: Vec<String> = manifest
            .contributions
            .renderers
            .iter()
            .flat_map(|renderer| &renderer.patterns)
            .filter_map(|pattern| UrlPattern::new(pattern))
            .filter_map(|pattern| {
                pattern
                    .as_str()
                    .split_once('/')
                    .map(|(host, _)| host.to_ascii_lowercase())
            })
            .collect();
        hosts.extend(
            manifest
                .capabilities
                .network
                .iter()
                .map(|host| host.as_str().to_ascii_lowercase()),
        );
        Self(hosts.into())
    }

    /// An https URL on one of those hosts, with no userinfo and no
    /// non-default port. A denial names the host, never the URL or path.
    pub fn check(&self, url: &str) -> Result<(), ApiError> {
        let parsed = Url::parse(url).map_err(|_| ApiError::Denied("url".to_owned()))?;
        let host = parsed.host_str().unwrap_or("url").to_ascii_lowercase();
        let bad = parsed.scheme() != "https"
            || parsed.port().is_some()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || !matches!(parsed.host(), Some(Host::Domain(_)));
        if bad || !self.0.iter().any(|allowed| host_matches(allowed, &host)) {
            return Err(ApiError::Denied(host));
        }
        Ok(())
    }

    /// The same rule for the link spans of the plugin's views.
    pub fn gate(&self) -> components::plugin_view::LinkGate {
        let hosts = self.clone();
        components::plugin_view::LinkGate::new(move |url| hosts.check(url).is_ok())
    }

    /// The rule for `plugin`: from its installed manifest, else from the
    /// catalog's; a plugin with neither opens nothing.
    pub fn of_plugin(plugin: &str, cx: &App) -> Self {
        cx.try_global::<super::PluginManager>()
            .and_then(|manager| manager.installed_manifest(plugin))
            .map(|manifest| Self::from_manifest(&manifest))
            .or_else(|| official::manifest(plugin).map(|m| Self::from_manifest(&m)))
            .unwrap_or_default()
    }
}

/// Per-instance UI sink: a plugin's `open-url` is checked against its own
/// manifest before the app bridge may open a browser. The backend wraps the
/// app's sink in one of these.
pub struct ScopedUi {
    inner: Arc<dyn UiSink>,
    hosts: Arc<OpenUrlHosts>,
    guard: StopGuard,
}

impl ScopedUi {
    pub fn new(inner: Arc<dyn UiSink>, hosts: OpenUrlHosts) -> Self {
        Self {
            inner,
            hosts: Arc::new(hosts),
            guard: StopGuard::default(),
        }
    }

    /// Refuses every call once the plugin stopped since `guard` was made.
    pub fn with_guard(mut self, guard: StopGuard) -> Self {
        self.guard = guard;
        self
    }
}

impl UiSink for ScopedUi {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        if let UiRequest::OpenUrl { url } = &request
            && let Err(e) = self.hosts.check(url)
        {
            return Box::pin(async { Err(e) });
        }
        if let Err(e) = self.guard.check() {
            return Box::pin(async { Err(e) });
        }
        self.inner.call_guarded(plugin, request, self.guard.clone())
    }

    fn set_image(
        &self,
        plugin: &str,
        view: ViewId,
        key: String,
        picture: PluginPicture,
        _guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        // The instance's own guard wins over the one the caller holds.
        let own = self.guard.clone();
        if let Err(e) = own.check() {
            return Box::pin(async { Err(e) });
        }
        self.inner.set_image(plugin, view, key, picture, own)
    }

    fn wrote(&self, plugin: &str) {
        self.inner.wrote(plugin);
    }

    fn denied(&self, plugin: &str, what: &str) {
        self.inner.denied(plugin, what);
    }

    fn stopped(&self, plugin: &str) {
        self.inner.stopped(plugin);
    }

    fn reloaded(&self, plugin: &str) {
        self.inner.reloaded(plugin);
    }

    fn web(
        &self,
        plugin: &str,
        request: WebRequest,
        _guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        // The instance's own guard wins over the one the caller holds.
        let own = self.guard.clone();
        if let Err(e) = own.check() {
            return Box::pin(async { Err(e) });
        }
        self.inner.web(plugin, request, own)
    }

    fn uninstalled(&self, plugin: &str, store: Option<[u8; 16]>) {
        self.inner.uninstalled(plugin, store);
    }

    fn installed_stores(&self, stores: Vec<[u8; 16]>) {
        self.inner.installed_stores(stores);
    }

    fn pin_notices(&self) {
        self.inner.pin_notices();
    }
}

/// Used by managers built without a UI (the GIF picker tests). Every request
/// is refused; no plugin view is made.
pub struct NoUi;

impl UiSink for NoUi {
    fn call(&self, _plugin: &str, _request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }
}

/// What the root view listens to.
#[derive(Clone, Debug)]
pub enum PluginUiEvent {
    /// A panel was opened; the root view should show it.
    Open(ViewId),
    /// A plugin asked for a window of its own (`ui.open-window`); the app
    /// opens it. The sizes are the plugin's wish, in logical pixels.
    OpenWindow {
        view: ViewId,
        width: Option<u32>,
        height: Option<u32>,
    },
    /// A panel changed; redraw.
    Changed(ViewId),
    /// A panel was closed (by the plugin, by the user, or because the plugin
    /// stopped); remove it from the right column. The plugin is not told.
    Closed(ViewId),
    /// A one-shot refresh came due; send `ViewEvent::Refresh` to the plugin.
    Refresh(ViewId),
}

/// Panels and one-shot refresh timers, all on the UI thread.
pub struct PluginUi {
    panels: HashMap<ViewId, Entity<PluginPanel>>,
    /// The app is locked: no web page may float above its cover.
    locked: bool,
}

impl EventEmitter<PluginUiEvent> for PluginUi {}

impl PluginUi {
    fn new() -> Self {
        Self {
            panels: HashMap::new(),
            locked: false,
        }
    }

    pub fn panel(&self, view: &ViewId) -> Option<&Entity<PluginPanel>> {
        self.panels.get(view)
    }

    /// The open panels and their titles, by view id.
    pub fn open_panels(&self, cx: &App) -> Vec<(ViewId, SharedString)> {
        let mut open: Vec<_> = self
            .panels
            .iter()
            .map(|(id, p)| (id.clone(), p.read(cx).title().clone()))
            .collect();
        open.sort();
        open
    }

    pub fn has_panel(&self, view: &ViewId) -> bool {
        self.panels.contains_key(view)
    }

    /// Host-assigned id: `<plugin>:<n>`, unique for the life of the app.
    fn view_id(&self, plugin: &str) -> ViewId {
        next_view_id(plugin)
    }

    fn open(&mut self, plugin: &str, tree: ViewTree, cx: &mut Context<Self>) -> ViewId {
        self.open_as(plugin, tree, None, None, None, cx)
    }

    /// A panel whose body is the web page `page` (`window` is set when the
    /// page is for a window of its own).
    fn open_web(
        &mut self,
        plugin: &str,
        page: WebPage,
        window: Option<WebWindow>,
        cx: &mut Context<Self>,
    ) -> ViewId {
        let policy = super::web::NavPolicy::of_plugin(plugin, cx);
        let owner = super::web::store_owner_of(plugin, cx);
        let factory = super::web::factory(plugin, owner, policy);
        self.open_web_with(plugin, page, window, factory, cx)
    }

    /// [`Self::open_web`] with the surface factory given (tests make fakes).
    pub fn open_web_with(
        &mut self,
        plugin: &str,
        page: WebPage,
        window: Option<WebWindow>,
        factory: components::plugin_web::WebFactory,
        cx: &mut Context<Self>,
    ) -> ViewId {
        let body = WebBody::new(page.url, factory);
        body.set_locked(self.locked);
        // The header comes from the page's spec; there is no view tree.
        let tree = ViewTree {
            nodes: Vec::new(),
            header: page.header,
        };
        let (title, size) = match window {
            Some(w) => {
                let title = if page.title.is_empty() {
                    w.title
                } else {
                    page.title
                };
                (title, Some((w.width, w.height)))
            }
            None => (page.title, None),
        };
        self.open_as(plugin, tree, Some(title), size, Some(body), cx)
    }

    /// A panel for a window of the plugin's: `title` is its title until the
    /// view's own heading replaces it, and the app is asked for the window.
    fn open_window(
        &mut self,
        plugin: &str,
        title: String,
        size: (Option<u32>, Option<u32>),
        tree: ViewTree,
        cx: &mut Context<Self>,
    ) -> ViewId {
        self.open_as(plugin, tree, Some(title), Some(size), None, cx)
    }

    fn open_as(
        &mut self,
        plugin: &str,
        tree: ViewTree,
        window_title: Option<String>,
        window: Option<(Option<u32>, Option<u32>)>,
        web: Option<WebBody>,
        cx: &mut Context<Self>,
    ) -> ViewId {
        let view = self.view_id(plugin);
        let mut title = tree_title(&tree);
        if title.is_empty()
            && let Some(own) = window_title
        {
            title = own.into();
        }
        let name = official::get(plugin)
            .map(|o| o.title)
            .unwrap_or(plugin)
            .to_owned();
        let panel = cx.new(|cx| {
            let mut p = PluginPanel::new(view.clone(), SharedString::from(name), title, cx);
            p.set_tree(Arc::new(tree), cx);
            // Link spans open under the rule of the plugin's `ui.open-url`.
            p.set_link_gate(OpenUrlHosts::of_plugin(plugin, cx).gate());
            p.set_web(web, cx);
            p
        });
        let id = view.clone();
        // The callback already runs inside an update of this entity: use
        // `this`, never a second update through a handle.
        cx.subscribe(&panel, move |this, _, event: &PluginPanelEvent, cx| {
            if matches!(event, PluginPanelEvent::Close) {
                this.close(&id, cx);
            }
        })
        .detach();
        let id = view.clone();
        cx.spawn(async move |this, cx| {
            // The root view may be drawing when the panel arrives.
            this.update(cx, |_, cx| {
                cx.emit(match window {
                    Some((width, height)) => PluginUiEvent::OpenWindow {
                        view: id,
                        width,
                        height,
                    },
                    None => PluginUiEvent::Open(id),
                })
            })
            .ok();
        })
        .detach();
        self.panels.insert(view.clone(), panel);
        view
    }

    /// Draws the panel of `view` again (a picture it shows changed).
    fn redraw(&self, view: &ViewId, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get(view) {
            panel.update(cx, |_, cx| cx.notify());
            cx.emit(PluginUiEvent::Changed(view.clone()));
        }
    }

    fn update_tree(&self, view: &ViewId, tree: ViewTree, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get(view) {
            // Another pull request in the same view: the header (and the
            // title of the view's window) follows it.
            let title = tree_title(&tree);
            panel.update(cx, |p, cx| {
                if !title.is_empty() {
                    p.set_title(title, cx);
                }
                p.set_tree(Arc::new(tree), cx)
            });
            cx.emit(PluginUiEvent::Changed(view.clone()));
        }
    }

    /// The step the plugin reports for `view`: its panel shows it (or clears
    /// it for `None`).
    fn set_progress(&self, view: &ViewId, step: Option<String>, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.get(view) {
            panel.update(cx, |p, cx| p.set_progress(step.map(SharedString::from), cx));
        }
    }

    fn patch_tree(&self, view: &ViewId, node: &str, tree: ViewTree, cx: &mut Context<Self>) {
        let Some(panel) = self.panels.get(view) else {
            return;
        };
        panel.update(cx, |p, cx| {
            let Some(old) = p.tree() else {
                p.set_tree(Arc::new(tree), cx);
                return;
            };
            let mut merged = (**old).clone();
            if client_plugin_view::apply_patch(&mut merged, node, tree).is_ok() {
                p.set_tree(Arc::new(merged), cx);
            }
        });
        cx.emit(PluginUiEvent::Changed(view.clone()));
    }

    /// The plugin closed its view (or the root view did).
    pub fn close(&mut self, view: &ViewId, cx: &mut Context<Self>) {
        if let Some(panel) = self.panels.remove(view) {
            // The page's native view goes with the panel: its memory comes
            // back now, not when the last reference to the panel drops.
            if let Some(web) = panel.read(cx).web() {
                web.release();
            }
            // Its pictures go with it, whoever closed it (the user too).
            components::plugin_images::forget(cx, view);
            cx.emit(PluginUiEvent::Closed(view.clone()));
        }
    }

    /// Loads `url` in the page of `view`, which must be a web page of
    /// `plugin`.
    fn web_navigate(
        &self,
        plugin: &str,
        view: &ViewId,
        url: &str,
        cx: &App,
    ) -> Result<(), ApiError> {
        let ours = view.split_once(':').is_some_and(|(id, _)| id == plugin);
        let web = self
            .panels
            .get(view)
            .filter(|_| ours)
            .and_then(|panel| panel.read(cx).web().cloned());
        match web {
            Some(web) => {
                web.navigate(url);
                Ok(())
            }
            None => Err(ApiError::Invalid("view".to_owned())),
        }
    }

    /// Tells the web pages of one window which panel is docked in its right
    /// column and whether an overlay covers that window: a native web view
    /// sits above everything GPUI draws, so the others and a covered one are
    /// hidden. Only the pages that window owns or docks are touched; another
    /// window's pages keep their state. Pages in windows of their own are not
    /// affected (they have no right column to lose).
    pub fn sync_web(
        &self,
        window: gpui::WindowId,
        docked: Option<&ViewId>,
        covered: bool,
        cx: &App,
    ) {
        for (view, panel) in &self.panels {
            let panel = panel.read(cx);
            if panel.is_windowed() {
                continue;
            }
            if let Some(web) = panel.web() {
                web.sync_docked(window, docked == Some(view), covered);
            }
        }
    }

    /// The app locked or unlocked: every page, docked or in a window of its
    /// own, is hidden while the cover is up, and pages opened meanwhile start
    /// hidden.
    pub fn set_locked(&mut self, locked: bool, cx: &App) {
        self.locked = locked;
        for panel in self.panels.values() {
            if let Some(web) = panel.read(cx).web() {
                web.set_locked(locked);
            }
        }
    }

    /// Closes every view of `plugin` (its panels, docked or popped out, in
    /// every window) without telling it: the plugin is disabled, gone or
    /// restarted, so a stale panel must not act. Other plugins' views stay.
    /// Answers how many were closed.
    pub fn close_plugin(&mut self, plugin: &str, cx: &mut Context<Self>) -> usize {
        let mut views: Vec<ViewId> = self
            .panels
            .keys()
            .filter(|view| view.split_once(':').is_some_and(|(id, _)| id == plugin))
            .cloned()
            .collect();
        views.sort();
        for view in &views {
            self.close(view, cx);
        }
        // Slash notes above composers go too; their count is not added.
        PluginNotes::close_plugin(plugin, cx);
        views.len()
    }
}

/// The app locked or unlocked: hides every plugin web page while the cover is
/// up (docked or in a window of its own) and shows them again after.
pub fn set_locked(locked: bool, cx: &mut App) {
    if let Some(handle) = cx.try_global::<PluginUiHandle>().cloned() {
        handle.0.update(cx, |ui, cx| ui.set_locked(locked, cx));
    }
}

/// `plugin` is disabled, uninstalled, crashed, replaced or reloaded: closes
/// its views in every window and declines its pending write prompts of an
/// instance that is gone, so nothing it left open can be approved or clicked.
/// A prompt of the live instance and other plugins are untouched.
pub fn stop_plugin(plugin: &str, cx: &mut App) {
    close_views(plugin, cx);
    if let Some(host) = cx.try_global::<crate::HostHooks>().copied() {
        (host.decline_plugin)(plugin, cx);
    } else {
        app_core::log::warn("stop plugin: host hooks missing, write prompts not declined");
    }
}

/// Closes `plugin`'s views in every window.
fn close_views(plugin: &str, cx: &mut App) {
    components::plugin_images::forget_plugin(cx, plugin);
    if let Some(handle) = cx.try_global::<PluginUiHandle>().cloned() {
        handle.0.update(cx, |ui, cx| {
            ui.close_plugin(plugin, cx);
        });
    }
}

/// The user (or the settings file) turned `plugin` off: its generation is
/// bumped at once, so what its instance has in flight is refused, and its
/// views and prompts close now, on this thread.
pub fn disable_plugin(plugin: &str, cx: &mut App) {
    if let Some(manager) = cx.try_global::<super::PluginManager>() {
        manager.bump_stop(plugin);
    }
    stop_plugin(plugin, cx);
}

fn tree_title(tree: &ViewTree) -> SharedString {
    tree.nodes
        .iter()
        .find_map(|n| match &n.kind {
            NodeKind::Heading(text) if !text.is_empty() => Some(SharedString::from(text.clone())),
            _ => None,
        })
        .unwrap_or_default()
}

/// The entity global the root view reads. Set when [`install`] runs.
#[derive(Clone)]
pub struct PluginUiHandle(pub Entity<PluginUi>);

impl Global for PluginUiHandle {}

/// What crosses to the main thread, with the plugin's id.
enum UiJob {
    Call(
        String,
        UiRequest,
        Option<StopGuard>,
        oneshot::Sender<Result<UiReply, ApiError>>,
    ),
    /// A `web` call, answered like [`UiJob::Call`].
    Web(
        String,
        WebRequest,
        Option<StopGuard>,
        oneshot::Sender<Result<UiReply, ApiError>>,
    ),
    /// [`UiSink::set_image`]: the plugin, view, key and the decoded picture.
    Image(
        String,
        ViewId,
        String,
        PluginPicture,
        Option<StopGuard>,
        oneshot::Sender<Result<UiReply, ApiError>>,
    ),
    /// [`UiSink::uninstalled`].
    Uninstalled(Option<[u8; 16]>),
    SweepStores(Vec<[u8; 16]>),
    /// [`UiSink::wrote`].
    Wrote(String),
    /// [`UiSink::denied`]: the plugin and the denial text.
    Denied(String, String),
    /// [`UiSink::stopped`] or [`UiSink::reloaded`].
    Stopped(String),
    /// [`UiSink::pin_notices`].
    PinNotices,
}

/// Carries UI calls to the main thread. Installed once, lazily, at startup.
#[derive(Clone)]
pub struct UiBridge {
    tx: mpsc::UnboundedSender<UiJob>,
}

impl Global for UiBridge {}

impl UiSink for UiBridge {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        self.send(plugin, request, None)
    }

    fn call_guarded(
        &self,
        plugin: &str,
        request: UiRequest,
        guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        self.send(plugin, request, Some(guard))
    }

    fn web(
        &self,
        plugin: &str,
        request: WebRequest,
        guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let (tx, rx) = oneshot::channel();
        let sent = self
            .tx
            .unbounded_send(UiJob::Web(plugin.to_owned(), request, Some(guard), tx))
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Err(ApiError::Unsupported);
            }
            rx.await.unwrap_or(Err(ApiError::Unsupported))
        })
    }

    fn set_image(
        &self,
        plugin: &str,
        view: ViewId,
        key: String,
        picture: PluginPicture,
        guard: StopGuard,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let (tx, rx) = oneshot::channel();
        let sent = self
            .tx
            .unbounded_send(UiJob::Image(
                plugin.to_owned(),
                view,
                key,
                picture,
                Some(guard),
                tx,
            ))
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Err(ApiError::Unsupported);
            }
            rx.await.unwrap_or(Err(ApiError::Unsupported))
        })
    }

    fn uninstalled(&self, _plugin: &str, store: Option<[u8; 16]>) {
        let _ = self.tx.unbounded_send(UiJob::Uninstalled(store));
    }

    fn installed_stores(&self, stores: Vec<[u8; 16]>) {
        let _ = self.tx.unbounded_send(UiJob::SweepStores(stores));
    }

    fn wrote(&self, plugin: &str) {
        // Nothing to drop once the app is gone.
        let _ = self.tx.unbounded_send(UiJob::Wrote(plugin.to_owned()));
    }

    fn denied(&self, plugin: &str, what: &str) {
        let _ = self
            .tx
            .unbounded_send(UiJob::Denied(plugin.to_owned(), what.to_owned()));
    }

    fn stopped(&self, plugin: &str) {
        let _ = self.tx.unbounded_send(UiJob::Stopped(plugin.to_owned()));
    }

    fn reloaded(&self, plugin: &str) {
        let _ = self.tx.unbounded_send(UiJob::Stopped(plugin.to_owned()));
    }

    fn pin_notices(&self) {
        let _ = self.tx.unbounded_send(UiJob::PinNotices);
    }
}

impl UiBridge {
    fn send(
        &self,
        plugin: &str,
        request: UiRequest,
        guard: Option<StopGuard>,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let (tx, rx) = oneshot::channel();
        let sent = self
            .tx
            .unbounded_send(UiJob::Call(plugin.to_owned(), request, guard, tx))
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Err(ApiError::Unsupported);
            }
            rx.await.unwrap_or(Err(ApiError::Unsupported))
        })
    }
}

/// Creates the UI entity and the bridge to it. Cheap and idempotent.
pub fn install(cx: &mut App) {
    if cx.try_global::<UiBridge>().is_some() {
        return;
    }
    let ui = cx.new(|_| PluginUi::new());
    cx.set_global(PluginUiHandle(ui.clone()));
    watch_enabled(cx);
    let (tx, mut rx) = mpsc::unbounded::<UiJob>();
    cx.set_global(UiBridge { tx });
    cx.spawn(async move |cx| {
        while let Some(job) = rx.next().await {
            match job {
                UiJob::Call(plugin, request, guard, reply) => {
                    // A stop is applied on this thread in order: a call that
                    // raced one is refused here, after the views closed.
                    let answer = match guard.as_ref().map(StopGuard::check) {
                        Some(Err(e)) => Err(e),
                        _ => cx.update(|cx| apply(&plugin, request, cx)),
                    };
                    let _ = reply.send(answer);
                }
                UiJob::Image(plugin, view, key, picture, guard, reply) => {
                    let answer = match guard.as_ref().map(StopGuard::check) {
                        Some(Err(e)) => Err(e),
                        _ => cx.update(|cx| apply_image(&plugin, &view, &key, picture, cx)),
                    };
                    let _ = reply.send(answer);
                }
                UiJob::Web(plugin, request, guard, reply) => {
                    let answer = match guard.as_ref().map(StopGuard::check) {
                        Some(Err(e)) => Err(e),
                        _ => cx.update(|cx| apply_web(&plugin, request, cx)),
                    };
                    let _ = reply.send(answer);
                }
                // After the `Stopped` job before it: no view of the plugin
                // holds its web data store any more.
                UiJob::Uninstalled(store) => cx.update(|_| {
                    if let Some(id) = store {
                        super::web::remove_data_store(id);
                    }
                }),
                // Once, at start: the stores no installed plugin owns go.
                UiJob::SweepStores(keep) => cx.update(|_| super::web::sweep_orphans(keep)),
                // The cards under the messages are fetched again the next
                // time they are drawn.
                UiJob::Wrote(plugin) => cx.update(|cx| {
                    let previews = cx.try_global::<super::previews::LinkPreviews>().cloned();
                    if let Some(previews) = previews {
                        previews.forget_plugin(&plugin, cx);
                    }
                }),
                UiJob::Denied(plugin, what) => {
                    cx.update(|cx| super::denied::notify(&plugin, &what, cx))
                }
                UiJob::Stopped(plugin) => cx.update(|cx| stop_plugin(&plugin, cx)),
                UiJob::PinNotices => cx.update(|cx| {
                    if let Some(manager) = cx.try_global::<super::manager::PluginManager>().cloned()
                    {
                        super::pin_notice::show_pending(&manager, cx);
                    }
                }),
            }
        }
    })
    .detach();
}

/// Plugins whose `enabled` is true in the current settings.
fn enabled_ids(cx: &App) -> std::collections::HashSet<String> {
    cx.try_global::<settings::SettingsStore>()
        .map(|store| {
            store
                .current()
                .plugins
                .entries
                .iter()
                .filter(|(_, entry)| entry.enabled)
                .map(|(id, _)| id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Turning a plugin off anywhere, including by editing `settings.json`,
/// stops it. A missing entry counts as off. The observer lives as long as
/// the app; it does no work while the settings do not change.
fn watch_enabled(cx: &mut App) {
    let mut was = enabled_ids(cx);
    cx.observe_global::<settings::SettingsStore>(move |cx| {
        let now = enabled_ids(cx);
        for id in was.difference(&now) {
            disable_plugin(id, cx);
        }
        was = now;
    })
    .detach();
}

/// A checked `web` call on the UI thread.
fn apply_web(plugin: &str, request: WebRequest, cx: &mut App) -> Result<UiReply, ApiError> {
    if !super::web::web_available() {
        return Err(ApiError::Unsupported);
    }
    let Some(handle) = cx.try_global::<PluginUiHandle>().cloned() else {
        return Err(ApiError::Unsupported);
    };
    match request {
        WebRequest::OpenPanel { page, .. } => {
            let view = handle
                .0
                .update(cx, |ui, cx| ui.open_web(plugin, page, None, cx));
            Ok(UiReply::View(view))
        }
        WebRequest::OpenWindow { window, page } => {
            let view = handle
                .0
                .update(cx, |ui, cx| ui.open_web(plugin, page, Some(window), cx));
            Ok(UiReply::View(view))
        }
        WebRequest::Navigate { view, url } => {
            handle.0.read(cx).web_navigate(plugin, &view, &url, cx)?;
            Ok(UiReply::Done)
        }
    }
}

/// Keeps a decoded picture of `view` and draws the view again: its panel, or
/// the link preview card it belongs to. The views whose pictures were dropped
/// to make room are drawn again too (they show their placeholder).
fn apply_image(
    plugin: &str,
    view: &ViewId,
    key: &str,
    picture: PluginPicture,
    cx: &mut App,
) -> Result<UiReply, ApiError> {
    // A view id is `<plugin>:<n>`: a plugin sets pictures of its own views.
    if !view.split_once(':').is_some_and(|(id, _)| id == plugin) {
        return Err(ApiError::Denied("view".into()));
    }
    // Only a view that is open takes a picture: a closed one would hold it
    // until the budget pushed it out.
    let panel = cx
        .try_global::<PluginUiHandle>()
        .cloned()
        .is_some_and(|handle| handle.0.read(cx).has_panel(view));
    let card = cx
        .try_global::<super::previews::LinkPreviews>()
        .is_some_and(|previews| previews.has_view(view));
    if !panel && !card {
        return Err(ApiError::Invalid("view".into()));
    }
    let evicted = components::plugin_images::set(cx, view, key, picture)
        .map_err(|_| ApiError::Limit("view".into()))?;
    redraw_view(view, cx);
    for gone in &evicted {
        redraw_view(gone, cx);
    }
    Ok(UiReply::Done)
}

/// Draws the panel or the link preview card of `view` again.
fn redraw_view(view: &ViewId, cx: &mut App) {
    if let Some(handle) = cx.try_global::<PluginUiHandle>().cloned() {
        handle.0.update(cx, |ui, cx| ui.redraw(view, cx));
    }
    if let Some(previews) = cx.try_global::<super::previews::LinkPreviews>().cloned() {
        previews.notify_view(view, cx);
    }
}

fn apply(plugin: &str, request: UiRequest, cx: &mut App) -> Result<UiReply, ApiError> {
    let Some(handle) = cx.try_global::<PluginUiHandle>().cloned() else {
        return Err(ApiError::Unsupported);
    };
    match request {
        UiRequest::OpenPanel { tree, .. } => {
            let view = handle.0.update(cx, |ui, cx| ui.open(plugin, tree, cx));
            Ok(UiReply::View(view))
        }
        UiRequest::OpenWindow {
            title,
            width,
            height,
            tree,
        } => {
            let view = handle.0.update(cx, |ui, cx| {
                ui.open_window(plugin, title, (width, height), tree, cx)
            });
            Ok(UiReply::View(view))
        }
        UiRequest::Update { view, tree } => {
            // A slash command's note lives in the composer, not in a panel.
            if PluginNotes::has(&view, cx) {
                PluginNotes::apply(&view, NoteOp::Replace(tree), cx);
                return Ok(UiReply::Done);
            }
            handle
                .0
                .update(cx, |ui, cx| ui.update_tree(&view, tree, cx));
            Ok(UiReply::Done)
        }
        UiRequest::Patch { view, node, tree } => {
            if PluginNotes::has(&view, cx) {
                PluginNotes::apply(&view, NoteOp::Patch { node, tree }, cx);
                return Ok(UiReply::Done);
            }
            handle
                .0
                .update(cx, |ui, cx| ui.patch_tree(&view, &node, tree, cx));
            Ok(UiReply::Done)
        }
        UiRequest::Progress { view, step } => {
            // The step shows in the panel of that view (docked or in its
            // window); a view without a panel (a link preview) ignores it.
            handle
                .0
                .update(cx, |ui, cx| ui.set_progress(&view, step, cx));
            Ok(UiReply::Done)
        }
        UiRequest::Close { view } => {
            if PluginNotes::apply(&view, NoteOp::Close, cx) {
                return Ok(UiReply::Done);
            }
            handle.0.update(cx, |ui, cx| ui.close(&view, cx));
            // Also a link preview's view, which has no panel; a plugin frees
            // only its own.
            if view.split_once(':').is_some_and(|(id, _)| id == plugin) {
                components::plugin_images::forget(cx, &view);
            }
            Ok(UiReply::Done)
        }
        UiRequest::RefreshAfter { view, seconds } => {
            // One bounded timer system for panels and link previews. Without
            // the service there is none: refused, not a panic on this thread.
            let Some(service) = cx.try_global::<super::previews::LinkPreviews>().cloned() else {
                return Err(ApiError::Unsupported);
            };
            service.refresh_after(&view, seconds, cx);
            Ok(UiReply::Done)
        }
        // Decoded by the backend and sent through `UiSink::set_image`; the
        // raw bytes never get to this thread.
        UiRequest::SetImage { .. } => Err(ApiError::Unsupported),
        UiRequest::Toast { text, kind } => {
            let name = official::get(plugin).map(|o| o.title).unwrap_or(plugin);
            let kind = match kind {
                PluginToastKind::Error | PluginToastKind::Warning => components::ToastKind::Error,
                PluginToastKind::Success => components::ToastKind::Success,
                PluginToastKind::Info => components::ToastKind::Info,
            };
            let message = t!(cx, "plugin-toast", name = name, text = text).into_owned();
            components::Toasts::push(
                cx,
                components::Toast::new(kind, SharedString::from(message)),
            );
            Ok(UiReply::Done)
        }
        UiRequest::Copy { text } => {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            Ok(UiReply::Done)
        }
        UiRequest::OpenUrl { url } => {
            cx.open_url(&url);
            Ok(UiReply::Done)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_url_hosts_accept_subdomains_of_a_wildcard_host() {
        let hosts = OpenUrlHosts(Arc::from(["*.atlassian.net".to_owned()]));
        assert!(hosts.check("https://acme.atlassian.net/browse/A-1").is_ok());
        assert!(hosts.check("https://atlassian.net/").is_err());
        assert!(hosts.check("https://evilatlassian.net/").is_err());
        assert!(hosts.check("http://acme.atlassian.net/").is_err());
    }

    /// A plugin's `refresh-after` reaches the UI thread through the bridge;
    /// without the link-preview service (an app or test that installs only
    /// the bridge) it is refused, never a panic on the UI thread.
    #[gpui::test]
    fn refresh_after_without_the_preview_service_is_refused(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            install(cx);
            let answer = apply(
                "standup-notes",
                UiRequest::RefreshAfter {
                    view: "standup-notes:1".into(),
                    seconds: 5,
                },
                cx,
            );
            assert!(matches!(answer, Err(ApiError::Unsupported)), "{answer:?}");
        });
    }

    /// `ui.update`, `ui.patch` and `ui.close` on a slash note's view id go to
    /// the note's composer, not to a panel; any other view is untouched.
    #[gpui::test]
    fn ui_calls_on_a_slash_notes_view_reach_its_composer(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;
        cx.update(|cx| {
            install(cx);
            let seen: Rc<RefCell<Vec<&'static str>>> = Rc::default();
            let log = seen.clone();
            let view: ViewId = "standup-notes:99".into();
            PluginNotes::register(
                view.clone(),
                Rc::new(move |op, _| {
                    log.borrow_mut().push(match op {
                        NoteOp::Replace(_) => "replace",
                        NoteOp::Patch { .. } => "patch",
                        NoteOp::Close => "close",
                    })
                }),
                cx,
            );
            let tree = || ViewTree::default();
            apply(
                "standup-notes",
                UiRequest::Update {
                    view: view.clone(),
                    tree: tree(),
                },
                cx,
            )
            .unwrap();
            apply(
                "standup-notes",
                UiRequest::Patch {
                    view: view.clone(),
                    node: "n".into(),
                    tree: tree(),
                },
                cx,
            )
            .unwrap();
            apply("standup-notes", UiRequest::Close { view: view.clone() }, cx).unwrap();
            assert_eq!(seen.borrow().as_slice(), ["replace", "patch", "close"]);
            PluginNotes::unregister(&view, cx);
            // Not a note any more: handled as a panel call (nothing to do).
            apply("standup-notes", UiRequest::Close { view }, cx).unwrap();
            assert_eq!(seen.borrow().len(), 3);
        });
    }

    fn picture() -> PluginPicture {
        let frame = image::RgbaImage::from_raw(1, 1, vec![0; 4]).unwrap();
        PluginPicture {
            image: Arc::new(gpui::RenderImage::new(vec![image::Frame::new(frame)])),
            width: 1,
            height: 1,
            bytes: 4,
        }
    }

    /// A plugin sets pictures of its own views, and only of a view that is
    /// open: a closed one would hold the picture for nothing.
    #[gpui::test]
    fn set_image_needs_an_open_view_of_the_plugin(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            install(cx);
            let foreign = apply_image("writer", &"other:1".into(), "k", picture(), cx);
            assert!(matches!(foreign, Err(ApiError::Denied(_))), "{foreign:?}");
            let closed = apply_image("writer", &"writer:1".into(), "k", picture(), cx);
            assert!(matches!(closed, Err(ApiError::Invalid(_))), "{closed:?}");
            assert_eq!(components::plugin_images::view_count(cx), 0);
        });
    }
}
