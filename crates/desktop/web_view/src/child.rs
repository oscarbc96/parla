//! The wry child web view (macOS WKWebView).

use url::Url;
use wry::raw_window_handle::HasWindowHandle;
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionResponse, WebView, WebViewBuilder,
    WebViewBuilderExtDarwin as _, WebViewExtDarwin as _,
};

use crate::Bounds;

/// A page load event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageLoad {
    Started,
    Finished,
}

type IpcFn = Box<dyn Fn(&str, &str) + 'static>;
type NavFn = Box<dyn Fn(&Url) -> bool + 'static>;
type NewWindowFn = Box<dyn Fn(&Url) + 'static>;
type LoadFn = Box<dyn Fn(PageLoad, &Url) + 'static>;

/// Builds a [`ChildWebView`]. Every handler runs on the main thread.
#[derive(Default)]
pub struct ChildWebViewBuilder {
    url: Option<String>,
    user_agent: Option<String>,
    incognito: bool,
    data_store: Option<[u8; 16]>,
    locked_down: bool,
    scripts: Vec<String>,
    ipc: Option<IpcFn>,
    navigation: Option<NavFn>,
    new_window: Option<NewWindowFn>,
    page_load: Option<LoadFn>,
}

impl ChildWebViewBuilder {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: Some(url.into()),
            ..Self::default()
        }
    }

    pub fn user_agent(mut self, ua: impl Into<String>) -> Self {
        self.user_agent = Some(ua.into());
        self
    }

    /// A non-persistent data store, dropped with the view.
    pub fn incognito(mut self, on: bool) -> Self {
        self.incognito = on;
        self
    }

    /// A persistent data store of its own (cookies, local storage), named by
    /// `id`; macOS 14 and later. Ignored with [`Self::incognito`]; on an older
    /// system WebKit would fall back to the shared default store, so callers
    /// pick incognito there instead.
    pub fn data_store_identifier(mut self, id: [u8; 16]) -> Self {
        self.data_store = Some(id);
        self
    }

    /// Denies downloads and every permission prompt WebKit raises through
    /// wry (camera and microphone capture). WebKit has no handler here for
    /// geolocation or notifications; those stay at the system default.
    pub fn locked_down(mut self, on: bool) -> Self {
        self.locked_down = on;
        self
    }

    /// A script run at document start in every page.
    pub fn initialization_script(mut self, script: impl Into<String>) -> Self {
        self.scripts.push(script.into());
        self
    }

    /// Receives `(page uri, message body)` from `window.ipc.postMessage`.
    pub fn ipc_handler(mut self, f: impl Fn(&str, &str) + 'static) -> Self {
        self.ipc = Some(Box::new(f));
        self
    }

    /// Decides each navigation: `true` loads it, `false` cancels it.
    /// An unparsable URL is cancelled without calling `f`.
    pub fn navigation_handler(mut self, f: impl Fn(&Url) -> bool + 'static) -> Self {
        self.navigation = Some(Box::new(f));
        self
    }

    /// Called for a new-window request. The native window is always denied;
    /// the handler decides what to do with the URL instead.
    pub fn new_window_handler(mut self, f: impl Fn(&Url) + 'static) -> Self {
        self.new_window = Some(Box::new(f));
        self
    }

    pub fn page_load_handler(mut self, f: impl Fn(PageLoad, &Url) + 'static) -> Self {
        self.page_load = Some(Box::new(f));
        self
    }

    /// Attaches the web view as a child of `window`.
    pub fn build_as_child<W: HasWindowHandle>(
        self,
        window: &W,
    ) -> Result<ChildWebView, wry::Error> {
        let mut b = WebViewBuilder::new().with_incognito(self.incognito);
        if let Some(url) = self.url {
            b = b.with_url(url);
        }
        if let Some(id) = self.data_store {
            b = b.with_data_store_identifier(id);
        }
        if self.locked_down {
            b = b
                .with_download_started_handler(|_, _| false)
                .with_permission_handler(|_| PermissionResponse::Deny);
        }
        if let Some(ua) = self.user_agent {
            b = b.with_user_agent(ua);
        }
        for s in self.scripts {
            b = b.with_initialization_script(s);
        }
        if let Some(ipc) = self.ipc {
            b = b.with_ipc_handler(move |req| ipc(&req.uri().to_string(), req.body()));
        }
        if let Some(nav) = self.navigation {
            b = b.with_navigation_handler(move |raw| Url::parse(&raw).is_ok_and(|u| nav(&u)));
        }
        // WKWebView drops new-window requests unless a handler exists.
        let new_window = self.new_window;
        b = b.with_new_window_req_handler(move |raw, _| {
            if let (Some(f), Ok(url)) = (&new_window, Url::parse(&raw)) {
                f(&url);
            }
            NewWindowResponse::Deny
        });
        if let Some(load) = self.page_load {
            b = b.with_on_page_load_handler(move |ev, raw| {
                if let Ok(url) = Url::parse(&raw) {
                    let ev = match ev {
                        PageLoadEvent::Started => PageLoad::Started,
                        PageLoadEvent::Finished => PageLoad::Finished,
                    };
                    load(ev, &url);
                }
            });
        }
        Ok(ChildWebView {
            inner: b.build_as_child(window)?,
        })
    }
}

/// A native web view child of a host window. Not `Send`; dropping it closes
/// the view and releases its WebKit processes.
pub struct ChildWebView {
    inner: WebView,
}

impl ChildWebView {
    pub fn builder(url: impl Into<String>) -> ChildWebViewBuilder {
        ChildWebViewBuilder::new(url)
    }

    pub fn set_bounds(&self, b: Bounds) -> Result<(), wry::Error> {
        self.inner.set_bounds(b.into())
    }

    /// Hides or shows the native view (it sits above host content).
    pub fn set_visible(&self, visible: bool) -> Result<(), wry::Error> {
        self.inner.set_visible(visible)
    }

    pub fn load_url(&self, url: &str) -> Result<(), wry::Error> {
        self.inner.load_url(url)
    }

    pub fn evaluate_script(&self, script: &str) -> Result<(), wry::Error> {
        self.inner.evaluate_script(script)
    }

    pub fn evaluate_script_with_callback(
        &self,
        script: &str,
        callback: impl Fn(String) + Send + 'static,
    ) -> Result<(), wry::Error> {
        self.inner.evaluate_script_with_callback(script, callback)
    }

    /// The wry view, for platform features not wrapped here (cookies).
    pub fn inner(&self) -> &WebView {
        &self.inner
    }
}

/// Removes the persistent data store `id` made by
/// [`ChildWebViewBuilder::data_store_identifier`]: drop every view using it
/// first. Runs on the main thread and answers later; a store that does not
/// exist or an older system is not an error worth surfacing, so the result is
/// handed to `done`.
pub fn remove_data_store(id: [u8; 16], done: impl FnOnce(Result<(), wry::Error>) + Send + 'static) {
    WebView::remove_data_store(&id, done);
}

/// Lists the persistent data stores this app holds (macOS 14 and later) and
/// hands them to `done` on the main thread, later. An error means they could
/// not be listed.
pub fn fetch_data_store_identifiers(
    done: impl FnOnce(Vec<[u8; 16]>) + Send + 'static,
) -> Result<(), wry::Error> {
    WebView::fetch_data_store_identifiers(done)
}

/// Hand a link to the default browser. The child is reaped on a short-lived
/// thread so it never lingers as a zombie.
pub fn open_external(url: &Url) {
    if let Ok(mut child) = std::process::Command::new("open").arg(url.as_str()).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}
