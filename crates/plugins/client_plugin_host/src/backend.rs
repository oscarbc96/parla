//! What a plugin host call needs from the app: the transport, the keychain
//! and the settings store, behind one object-safe trait. Plain owned data
//! only, so `client_plugin_host` stays free of the app's crates.

#[cfg(any(test, feature = "test-support"))]
use std::collections::BTreeMap;
use std::path::PathBuf;
#[cfg(any(test, feature = "test-support"))]
use std::sync::Mutex;

use futures::future::BoxFuture;

use crate::manifest::PluginId;
use client_plugin_view::{HeaderSpec, NodeId, ViewId, ViewTree};

/// One HTTP request, as a plugin asked for it and as the host passes it on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Already clamped by the host to 30,000 ms; never zero.
    pub timeout_ms: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    /// The wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// The backend's answer to one request (redirects are not followed there).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// One program run, already checked against the grant: `path` is where
/// `program` resolves now, the same place as at consent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecRequest {
    /// The bare name the plugin asked for, for logs and the UI.
    pub program: String,
    /// The absolute path to run.
    pub path: PathBuf,
    pub args: Vec<String>,
}

/// One run that changes something outside the app (a `write` shape of the
/// grant), as the user is asked about it before it runs: the command and,
/// apart from it, the free text it carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRun {
    /// The bare program name.
    pub program: String,
    /// The arguments in order. The free text is not in them: its argument
    /// is its fixed prefix followed by [`WriteRun::TEXT_MARK`] (`--body=…`).
    pub args: Vec<String>,
    /// The free text exactly as it will be passed, when the shape has one.
    pub text: Option<String>,
}

impl WriteRun {
    /// Stands for the free text in [`WriteRun::args`].
    pub const TEXT_MARK: &'static str = "\u{2026}";
}

/// What a finished program gave back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// One `ui` call the host has checked: the capability, the ownership of the
/// view, the gesture rule and every tree (converted and validated). The app
/// decides how to draw it.
#[derive(Clone, Debug, PartialEq)]
pub enum UiRequest {
    /// Answered with [`UiReply::View`]: the id of the new panel view.
    OpenPanel {
        panel_id: String,
        tree: ViewTree,
    },
    /// Answered with [`UiReply::View`]: the id of the new window's view.
    /// `width` and `height` are the plugin's wish; the app clamps them.
    OpenWindow {
        title: String,
        width: Option<u32>,
        height: Option<u32>,
        tree: ViewTree,
    },
    Update {
        view: ViewId,
        tree: ViewTree,
    },
    /// `tree` replaces the subtree rooted at `node`
    /// ([`client_plugin_view::apply_patch`]).
    Patch {
        view: ViewId,
        node: NodeId,
        tree: ViewTree,
    },
    Close {
        view: ViewId,
    },
    /// The view's progress step: plain text of at most 120 bytes, never
    /// blank; `None` clears it. The host also sends `None` when the guest
    /// call that set it returns.
    Progress {
        view: ViewId,
        step: Option<String>,
    },
    /// `seconds` is at least 5.
    RefreshAfter {
        view: ViewId,
        seconds: u32,
    },
    /// A picture the plugin made for the view's `image` nodes whose `src` is
    /// `view:<key>`. The host checked the owner, the key, the size
    /// ([`MAX_IMAGE_BYTES`]) and the count per view; the app decodes the
    /// bytes (PNG at most 2048 px a side, SVG drawn without fonts or
    /// external files) and answers [`ApiError::Invalid`] when it cannot.
    SetImage {
        view: ViewId,
        key: String,
        format: ImageFormat,
        bytes: Vec<u8>,
    },
    /// Plain text of at most 200 bytes.
    Toast {
        text: String,
        kind: ToastKind,
    },
    Copy {
        text: String,
    },
    /// An https URL.
    OpenUrl {
        url: String,
    },
}

/// How the bytes of a [`UiRequest::SetImage`] are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Svg,
}

/// Most bytes `ui.set-image` takes.
pub const MAX_IMAGE_BYTES: usize = 256 * 1024;

/// A web page the host checked: https, a host of the plugin's `web` grant,
/// no port, user info or IP address, a title of at most 100 bytes and a
/// header that passed the view rules. The app draws its own chrome and the
/// header around it.
#[derive(Clone, Debug, PartialEq)]
pub struct WebPage {
    pub url: String,
    pub title: String,
    pub header: Option<HeaderSpec>,
}

/// The window a web page opens in. `width` and `height` are the plugin's
/// wish; the app clamps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebWindow {
    pub title: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// One `web` call that reached the backend, as the in-memory backend keeps
/// it.
#[derive(Clone, Debug, PartialEq)]
pub enum WebRequest {
    OpenPanel { panel_id: String, page: WebPage },
    OpenWindow { window: WebWindow, page: WebPage },
    Navigate { view: ViewId, url: String },
}

/// The backend's answer to a [`UiRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiReply {
    /// The view `open-panel` made.
    View(ViewId),
    Done,
}

/// What `host.get-app-info` reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub app_version: String,
    pub platform: String,
    pub locale: String,
    pub appearance: Appearance,
    pub density: Density,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Compact,
    Cozy,
}

/// A declared setting's value; the host maps it to the WIT variant.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    Text(String),
    Number(f64),
    Toggle(bool),
    Choice(String),
}

/// A host call's failure, mapped one to one onto the WIT `error` variant.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("denied: {0}")]
    Denied(String),
    #[error("unsupported")]
    Unsupported,
    #[error("not found")]
    NotFound,
    #[error("limit: {0}")]
    Limit(String),
    #[error("invalid: {0}")]
    Invalid(String),
    #[error("offline")]
    Offline,
    #[error("cancelled")]
    Cancelled,
    #[error("failed: {0}")]
    Failed(String),
}

/// The app side of the host API. Futures are boxed like
/// [`store::AppStore`](store::AppStore)'s, so implementations stay object
/// safe. A `plugin` argument namespaces every call to one plugin.
pub trait HostBackend: Send + Sync + 'static {
    /// The running app's version, platform, locale and appearance.
    fn app_info(&self) -> AppInfo;

    /// Sends one request. The implementation does not follow redirects and
    /// does not add cookies. It sets `User-Agent: Parla-Plugin/<id>`, reads at
    /// most `max_body` bytes of the body and returns [`ApiError::Limit`]
    /// naming `response body` when there are more.
    fn http_fetch(
        &self,
        plugin: &PluginId,
        request: HttpRequest,
        max_body: usize,
    ) -> BoxFuture<'_, Result<HttpResponse, ApiError>>;

    /// Counts the times the user cancelled this plugin's requests (the
    /// panel's Cancel). A batch compares it with the value it saw at its
    /// start, so a request still queued when Cancel ran is not started.
    /// Backends without a Cancel stay at 0.
    fn cancel_epoch(&self) -> u64 {
        0
    }

    fn secret_get(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<String>, ApiError>>;

    fn secret_set(
        &self,
        plugin: &PluginId,
        key: &str,
        value: &str,
    ) -> BoxFuture<'_, Result<(), ApiError>>;

    fn secret_delete(&self, plugin: &PluginId, key: &str) -> BoxFuture<'_, Result<(), ApiError>>;

    /// Every key the plugin has, sorted; the host caps the count.
    fn secret_keys(&self, plugin: &PluginId) -> BoxFuture<'_, Result<Vec<String>, ApiError>>;

    /// One declared setting, or `None` when it has no value yet.
    fn setting(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<SettingValue>, ApiError>>;

    /// Where `program` (a bare name) is on the user's login `PATH` right
    /// now, or `None` when it is not there. The host compares it with the
    /// path stored in the grant at consent before every run. The default
    /// finds nothing, so every run is refused.
    fn exec_resolve(&self, _plugin: &PluginId, _program: &str) -> Option<PathBuf> {
        None
    }

    /// Runs one program the host has already checked against the grant; the
    /// app calls [`run_process`](crate::exec::run_process). The default
    /// refuses.
    fn exec_run(
        &self,
        _plugin: &PluginId,
        _request: ExecRequest,
    ) -> BoxFuture<'_, Result<ExecOutput, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// Asks the user whether `plugin` may make this write run, before
    /// [`exec_run`](Self::exec_run) is called for it. `Ok` only for a yes;
    /// [`ApiError::Cancelled`] when the user said no or did not answer in
    /// time. The host stops the call's clock while this is pending and gives
    /// up after [`EXEC_CONFIRM_LIMIT`](crate::exec::EXEC_CONFIRM_LIMIT). The
    /// default has nobody to ask and refuses, so no write runs unconfirmed.
    fn exec_confirm(
        &self,
        _plugin: &PluginId,
        _write: WriteRun,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async {
            Err(ApiError::Denied(
                "exec: nobody to confirm the write".to_owned(),
            ))
        })
    }

    /// A host call of `plugin` was refused with [`ApiError::Denied`]; `what`
    /// is the denial text (`network: <host>`), never a URL or a path. The
    /// app tells the user; the default does nothing.
    fn denied(&self, _plugin: &PluginId, _what: &str) {}

    /// Carries out one checked `ui` call. The default refuses.
    fn ui(
        &self,
        _plugin: &PluginId,
        _request: UiRequest,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// Whether this host has an embedded web view (`web.available`). The
    /// default is no: where it is false the open functions answer
    /// [`ApiError::Unsupported`].
    fn web_available(&self) -> bool {
        false
    }

    /// Opens a checked page in the plugin's panel `panel_id` and answers
    /// with the new view's id. The default refuses.
    fn web_open_panel(
        &self,
        _plugin: &PluginId,
        _panel_id: String,
        _page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// Opens a checked page in a new window and answers with the new view's
    /// id. The default refuses.
    fn web_open_window(
        &self,
        _plugin: &PluginId,
        _window: WebWindow,
        _page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    /// Loads a checked URL in a web view the plugin owns. The default
    /// refuses.
    fn web_navigate(
        &self,
        _plugin: &PluginId,
        _view: ViewId,
        _url: String,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }
}

/// A backend that refuses every call, for instances made without the app
/// (the engine's own tests).
pub struct RefusingBackend;

impl HostBackend for RefusingBackend {
    fn app_info(&self) -> AppInfo {
        AppInfo {
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            platform: std::env::consts::OS.to_owned(),
            locale: "en".to_owned(),
            appearance: Appearance::Light,
            density: Density::Cozy,
        }
    }

    fn http_fetch(
        &self,
        _plugin: &PluginId,
        _request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'_, Result<HttpResponse, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn secret_get(
        &self,
        _plugin: &PluginId,
        _key: &str,
    ) -> BoxFuture<'_, Result<Option<String>, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn secret_set(
        &self,
        _plugin: &PluginId,
        _key: &str,
        _value: &str,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn secret_delete(&self, _plugin: &PluginId, _key: &str) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn secret_keys(&self, _plugin: &PluginId) -> BoxFuture<'_, Result<Vec<String>, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn setting(
        &self,
        _plugin: &PluginId,
        _key: &str,
    ) -> BoxFuture<'_, Result<Option<SettingValue>, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn exec_resolve(&self, _plugin: &PluginId, _program: &str) -> Option<PathBuf> {
        None
    }

    fn exec_run(
        &self,
        _plugin: &PluginId,
        _request: ExecRequest,
    ) -> BoxFuture<'_, Result<ExecOutput, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }

    fn ui(
        &self,
        _plugin: &PluginId,
        _request: UiRequest,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Failed("no plugin backend".to_owned())) })
    }
}

/// A scripted in-memory backend: HTTP answers come from a queue, secrets and
/// settings from maps keyed by plugin, programs from a map of resolved paths
/// and a queue of outputs, and `ui` calls are recorded.
#[cfg(any(test, feature = "test-support"))]
pub struct MemoryBackend {
    state: Mutex<MemoryState>,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
struct MemoryState {
    requests: Vec<HttpRequest>,
    responses: std::collections::VecDeque<Result<HttpResponse, ApiError>>,
    secrets: BTreeMap<(String, String), String>,
    settings: BTreeMap<(String, String), SettingValue>,
    programs: BTreeMap<String, PathBuf>,
    exec_requests: Vec<ExecRequest>,
    exec_outputs: std::collections::VecDeque<Result<ExecOutput, ApiError>>,
    exec_confirms: Vec<WriteRun>,
    exec_answers: std::collections::VecDeque<(std::time::Duration, Result<(), ApiError>)>,
    ui_requests: Vec<UiRequest>,
    ui_replies: std::collections::VecDeque<Result<UiReply, ApiError>>,
    web_available: bool,
    web_requests: Vec<WebRequest>,
    panels_opened: u32,
    windows_opened: u32,
    denials: Vec<(String, String)>,
    /// Polls each HTTP request stays pending, so tests can overlap them.
    http_yields: u32,
    http_in_flight: usize,
    http_peak: usize,
    cancels: u64,
}

#[cfg(any(test, feature = "test-support"))]
impl MemoryBackend {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MemoryState::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Queues one HTTP answer. With no answer left the backend replies 200
    /// with an empty body.
    pub fn script(&self, status: u16, headers: Vec<(String, String)>, body: Vec<u8>) {
        self.lock().responses.push_back(Ok(HttpResponse {
            status,
            headers,
            body,
        }));
    }

    /// Every HTTP request from now on stays pending for `polls` polls before
    /// it is answered, so concurrent requests overlap.
    pub fn script_http_yields(&self, polls: u32) {
        self.lock().http_yields = polls;
    }

    /// The user cancels the plugin's requests (what the panel's Cancel does).
    pub fn cancel_requests(&self) {
        self.lock().cancels += 1;
    }

    /// The most HTTP requests that were pending at once.
    pub fn http_peak_in_flight(&self) -> usize {
        self.lock().http_peak
    }

    /// Queues one HTTP error.
    pub fn script_error(&self, error: ApiError) {
        self.lock().responses.push_back(Err(error));
    }

    /// Every request that reached the backend, in order.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.lock().requests.clone()
    }

    pub fn set_secret(&self, plugin: &str, key: &str, value: &str) {
        self.lock()
            .secrets
            .insert((plugin.to_owned(), key.to_owned()), value.to_owned());
    }

    pub fn set_setting(&self, plugin: &str, key: &str, value: SettingValue) {
        self.lock()
            .settings
            .insert((plugin.to_owned(), key.to_owned()), value);
    }

    /// Where `exec_resolve` finds `program` from now on.
    pub fn set_program(&self, program: &str, path: impl Into<PathBuf>) {
        self.lock().programs.insert(program.to_owned(), path.into());
    }

    /// `exec_resolve` no longer finds `program`.
    pub fn remove_program(&self, program: &str) {
        self.lock().programs.remove(program);
    }

    /// Queues the answer to one `exec_run`. With no answer left the backend
    /// behaves like `echo`: exit code 0 and the arguments joined by spaces,
    /// with a newline, on stdout.
    pub fn script_exec(&self, answer: Result<ExecOutput, ApiError>) {
        self.lock().exec_outputs.push_back(answer);
    }

    /// Queues the answer to one write confirmation, given after `wait`.
    /// With no answer left a write is allowed at once.
    pub fn script_exec_confirm(&self, wait: std::time::Duration, answer: Result<(), ApiError>) {
        self.lock().exec_answers.push_back((wait, answer));
    }

    /// Every write the user was asked about, in order.
    pub fn exec_confirms(&self) -> Vec<WriteRun> {
        self.lock().exec_confirms.clone()
    }

    /// Every program run that reached the backend, in order.
    pub fn exec_requests(&self) -> Vec<ExecRequest> {
        self.lock().exec_requests.clone()
    }

    /// Queues the answer to one `ui` call. With no answer left `open-panel`
    /// is answered with a new view id (`panel-1`, `panel-2`, ...) and every
    /// other call with [`UiReply::Done`].
    pub fn script_ui(&self, answer: Result<UiReply, ApiError>) {
        self.lock().ui_replies.push_back(answer);
    }

    /// Every `ui` call that reached the backend, in order.
    pub fn ui_requests(&self) -> Vec<UiRequest> {
        self.lock().ui_requests.clone()
    }

    /// Whether the backend reports an embedded web view (`web.available`).
    /// Without it the open and navigate calls answer `unsupported`.
    pub fn set_web_available(&self, available: bool) {
        self.lock().web_available = available;
    }

    /// Every `web` call that reached the backend, in order.
    pub fn web_requests(&self) -> Vec<WebRequest> {
        self.lock().web_requests.clone()
    }

    /// Every refusal reported through [`HostBackend::denied`], as
    /// `(plugin, what)`, in order.
    pub fn denials(&self) -> Vec<(String, String)> {
        self.lock().denials.clone()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Default for MemoryBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl HostBackend for MemoryBackend {
    fn denied(&self, plugin: &PluginId, what: &str) {
        self.lock()
            .denials
            .push((plugin.as_str().to_owned(), what.to_owned()));
    }

    fn cancel_epoch(&self) -> u64 {
        self.lock().cancels
    }

    fn app_info(&self) -> AppInfo {
        AppInfo {
            app_version: "0.0.0-test".to_owned(),
            platform: "test".to_owned(),
            locale: "en".to_owned(),
            appearance: Appearance::Dark,
            density: Density::Cozy,
        }
    }

    fn http_fetch(
        &self,
        _plugin: &PluginId,
        request: HttpRequest,
        _max_body: usize,
    ) -> BoxFuture<'_, Result<HttpResponse, ApiError>> {
        let mut state = self.lock();
        state.requests.push(request);
        let answer = state.responses.pop_front().unwrap_or(Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: Vec::new(),
        }));
        state.http_in_flight += 1;
        state.http_peak = state.http_peak.max(state.http_in_flight);
        let polls = state.http_yields;
        drop(state);
        Box::pin(async move {
            for _ in 0..polls {
                YieldNow(false).await;
            }
            self.lock().http_in_flight -= 1;
            answer
        })
    }

    fn secret_get(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<String>, ApiError>> {
        let value = self
            .lock()
            .secrets
            .get(&(plugin.as_str().to_owned(), key.to_owned()))
            .cloned();
        Box::pin(async move { Ok(value) })
    }

    fn secret_set(
        &self,
        plugin: &PluginId,
        key: &str,
        value: &str,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        self.lock().secrets.insert(
            (plugin.as_str().to_owned(), key.to_owned()),
            value.to_owned(),
        );
        Box::pin(async { Ok(()) })
    }

    fn secret_delete(&self, plugin: &PluginId, key: &str) -> BoxFuture<'_, Result<(), ApiError>> {
        self.lock()
            .secrets
            .remove(&(plugin.as_str().to_owned(), key.to_owned()));
        Box::pin(async { Ok(()) })
    }

    fn secret_keys(&self, plugin: &PluginId) -> BoxFuture<'_, Result<Vec<String>, ApiError>> {
        let keys: Vec<String> = self
            .lock()
            .secrets
            .keys()
            .filter(|(id, _)| id == plugin.as_str())
            .map(|(_, key)| key.clone())
            .collect();
        Box::pin(async move { Ok(keys) })
    }

    fn setting(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<SettingValue>, ApiError>> {
        let value = self
            .lock()
            .settings
            .get(&(plugin.as_str().to_owned(), key.to_owned()))
            .cloned();
        Box::pin(async move { Ok(value) })
    }

    fn exec_resolve(&self, _plugin: &PluginId, program: &str) -> Option<PathBuf> {
        self.lock().programs.get(program).cloned()
    }

    fn exec_confirm(
        &self,
        _plugin: &PluginId,
        write: WriteRun,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let mut state = self.lock();
        state.exec_confirms.push(write);
        let (wait, answer) = state
            .exec_answers
            .pop_front()
            .unwrap_or((std::time::Duration::ZERO, Ok(())));
        Box::pin(async move {
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            answer
        })
    }

    fn exec_run(
        &self,
        _plugin: &PluginId,
        request: ExecRequest,
    ) -> BoxFuture<'_, Result<ExecOutput, ApiError>> {
        let mut state = self.lock();
        let answer = state.exec_outputs.pop_front().unwrap_or_else(|| {
            Ok(ExecOutput {
                exit_code: 0,
                stdout: format!("{}\n", request.args.join(" ")).into_bytes(),
                stderr: Vec::new(),
            })
        });
        state.exec_requests.push(request);
        Box::pin(async move { answer })
    }

    fn ui(
        &self,
        _plugin: &PluginId,
        request: UiRequest,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        let mut state = self.lock();
        let answer = match state.ui_replies.pop_front() {
            Some(answer) => answer,
            None if matches!(request, UiRequest::OpenPanel { .. }) => {
                state.panels_opened += 1;
                Ok(UiReply::View(format!("panel-{}", state.panels_opened)))
            }
            None if matches!(request, UiRequest::OpenWindow { .. }) => {
                state.windows_opened += 1;
                Ok(UiReply::View(format!("window-{}", state.windows_opened)))
            }
            None => Ok(UiReply::Done),
        };
        state.ui_requests.push(request);
        Box::pin(async move { answer })
    }

    fn web_available(&self) -> bool {
        self.lock().web_available
    }

    fn web_open_panel(
        &self,
        _plugin: &PluginId,
        panel_id: String,
        page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        let mut state = self.lock();
        let answer = if state.web_available {
            state.panels_opened += 1;
            state
                .web_requests
                .push(WebRequest::OpenPanel { panel_id, page });
            Ok(format!("panel-{}", state.panels_opened))
        } else {
            Err(ApiError::Unsupported)
        };
        Box::pin(async move { answer })
    }

    fn web_open_window(
        &self,
        _plugin: &PluginId,
        window: WebWindow,
        page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        let mut state = self.lock();
        let answer = if state.web_available {
            state.windows_opened += 1;
            state
                .web_requests
                .push(WebRequest::OpenWindow { window, page });
            Ok(format!("window-{}", state.windows_opened))
        } else {
            Err(ApiError::Unsupported)
        };
        Box::pin(async move { answer })
    }

    fn web_navigate(
        &self,
        _plugin: &PluginId,
        view: ViewId,
        url: String,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let mut state = self.lock();
        let answer = if state.web_available {
            state.web_requests.push(WebRequest::Navigate { view, url });
            Ok(())
        } else {
            Err(ApiError::Unsupported)
        };
        Box::pin(async move { answer })
    }
}

/// Returns `Pending` once (and wakes itself), then `Ready`.
#[cfg(any(test, feature = "test-support"))]
struct YieldNow(bool);

#[cfg(any(test, feature = "test-support"))]
impl Future for YieldNow {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            return std::task::Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}
