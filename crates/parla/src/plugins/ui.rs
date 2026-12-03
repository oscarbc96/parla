//! The app side of `parla:plugin/ui` (spec 9.10).
//!
//! Guest calls run off the UI thread; every UI request is carried to the main
//! thread through one unbounded channel and answered through a oneshot. The
//! [`PluginUi`] entity owns the panels and the refresh timers; the root view
//! shows the open panel in its right column.

use components::plugin_panel::{PluginPanel, PluginPanelEvent};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, SharedString};
use plugin_host::backend::{ApiError, ToastKind as PluginToastKind, UiReply, UiRequest};
use plugin_host::caps::UrlPattern;
use plugin_host::manifest::Manifest;
use plugin_view::{NodeKind, ViewId, ViewTree};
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

/// How a plugin's `ui` call reaches the app. The manager gives one to every
/// backend; the real one hops to the UI thread, tests script it.
pub trait UiSink: Send + Sync {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>>;

    /// A write `plugin` ran through `exec` succeeded (a comment was posted,
    /// a review submitted): what the app cached from it is stale. The app
    /// drops the plugin's link previews; the default does nothing.
    fn wrote(&self, _plugin: &str) {}

    /// A host call of `plugin` was refused (`what` is `network: <host>`):
    /// the app shows the permission toast. The default does nothing.
    fn denied(&self, _plugin: &str, _what: &str) {}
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
        if bad || !self.0.iter().any(|allowed| allowed == &host) {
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
}

impl ScopedUi {
    pub fn new(inner: Arc<dyn UiSink>, hosts: OpenUrlHosts) -> Self {
        Self {
            inner,
            hosts: Arc::new(hosts),
        }
    }
}

impl UiSink for ScopedUi {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        if let UiRequest::OpenUrl { url } = &request
            && let Err(e) = self.hosts.check(url)
        {
            return Box::pin(async { Err(e) });
        }
        self.inner.call(plugin, request)
    }

    fn wrote(&self, plugin: &str) {
        self.inner.wrote(plugin);
    }

    fn denied(&self, plugin: &str, what: &str) {
        self.inner.denied(plugin, what);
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
    /// A panel changed; redraw.
    Changed(ViewId),
    /// A panel was closed by the plugin; remove it from the right column.
    Closed(ViewId),
    /// A one-shot refresh came due; send `ViewEvent::Refresh` to the plugin.
    Refresh(ViewId),
}

/// Panels and one-shot refresh timers, all on the UI thread.
pub struct PluginUi {
    panels: HashMap<ViewId, Entity<PluginPanel>>,
}

impl EventEmitter<PluginUiEvent> for PluginUi {}

impl PluginUi {
    fn new() -> Self {
        Self {
            panels: HashMap::new(),
        }
    }

    pub fn panel(&self, view: &ViewId) -> Option<&Entity<PluginPanel>> {
        self.panels.get(view)
    }

    pub fn has_panel(&self, view: &ViewId) -> bool {
        self.panels.contains_key(view)
    }

    /// Host-assigned id: `<plugin>:<n>`, unique for the life of the app.
    fn view_id(&self, plugin: &str) -> ViewId {
        next_view_id(plugin)
    }

    fn open(&mut self, plugin: &str, tree: ViewTree, cx: &mut Context<Self>) -> ViewId {
        let view = self.view_id(plugin);
        let title = tree_title(&tree);
        let name = official::get(plugin)
            .map(|o| o.title)
            .unwrap_or(plugin)
            .to_owned();
        let panel = cx.new(|cx| {
            let mut p = PluginPanel::new(view.clone(), SharedString::from(name), title, cx);
            p.set_tree(Arc::new(tree), cx);
            // Link spans open under the rule of the plugin's `ui.open-url`.
            p.set_link_gate(OpenUrlHosts::of_plugin(plugin, cx).gate());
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
            this.update(cx, |_, cx| cx.emit(PluginUiEvent::Open(id)))
                .ok();
        })
        .detach();
        self.panels.insert(view.clone(), panel);
        view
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
            if plugin_view::apply_patch(&mut merged, node, tree).is_ok() {
                p.set_tree(Arc::new(merged), cx);
            }
        });
        cx.emit(PluginUiEvent::Changed(view.clone()));
    }

    /// The plugin closed its view (or the root view did).
    pub fn close(&mut self, view: &ViewId, cx: &mut Context<Self>) {
        if self.panels.remove(view).is_some() {
            cx.emit(PluginUiEvent::Closed(view.clone()));
        }
    }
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
        oneshot::Sender<Result<UiReply, ApiError>>,
    ),
    /// [`UiSink::wrote`].
    Wrote(String),
    /// [`UiSink::denied`]: the plugin and the denial text.
    Denied(String, String),
}

/// Carries UI calls to the main thread. Installed once, lazily, at startup.
#[derive(Clone)]
pub struct UiBridge {
    tx: mpsc::UnboundedSender<UiJob>,
}

impl Global for UiBridge {}

impl UiSink for UiBridge {
    fn call(&self, plugin: &str, request: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let (tx, rx) = oneshot::channel();
        let sent = self
            .tx
            .unbounded_send(UiJob::Call(plugin.to_owned(), request, tx))
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Err(ApiError::Unsupported);
            }
            rx.await.unwrap_or(Err(ApiError::Unsupported))
        })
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
}

/// Creates the UI entity and the bridge to it. Cheap and idempotent.
pub fn install(cx: &mut App) {
    if cx.try_global::<UiBridge>().is_some() {
        return;
    }
    let ui = cx.new(|_| PluginUi::new());
    cx.set_global(PluginUiHandle(ui.clone()));
    let (tx, mut rx) = mpsc::unbounded::<UiJob>();
    cx.set_global(UiBridge { tx });
    cx.spawn(async move |cx| {
        while let Some(job) = rx.next().await {
            match job {
                UiJob::Call(plugin, request, reply) => {
                    let answer = cx.update(|cx| apply(&plugin, request, cx));
                    let _ = reply.send(answer);
                }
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
            }
        }
    })
    .detach();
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
        UiRequest::Update { view, tree } => {
            handle
                .0
                .update(cx, |ui, cx| ui.update_tree(&view, tree, cx));
            Ok(UiReply::Done)
        }
        UiRequest::Patch { view, node, tree } => {
            handle
                .0
                .update(cx, |ui, cx| ui.patch_tree(&view, &node, tree, cx));
            Ok(UiReply::Done)
        }
        UiRequest::Close { view } => {
            handle.0.update(cx, |ui, cx| ui.close(&view, cx));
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
}
