//! The app side of the plugin host API for the official providers: HTTPS to
//! the hosts the manifest grants, the plugin secrets store, the plugin's
//! `plugins.<id>.config` settings and the app info.
//!
//! `http_fetch` follows the [`HostBackend`] contract: https only, no
//! redirects (the host follows them itself, checking each host), no cookies,
//! `User-Agent: Parla-Plugin/<id>`, and the body read up to the cap it is
//! given. The transport is a small trait ([`Transport`]) so tests script
//! responses without the network.
//!
//! A name that resolves to a loopback, link-local, private or otherwise
//! non-public address is refused: [`HttpTransport`] installs a resolver
//! ([`PublicResolver`]) that drops those addresses before any connection is
//! made. Refusals and failures name the host and status only, never the URL,
//! path or query (the Klipy key is a path segment, the Giphy key a query
//! parameter).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use client_plugin_host::backend::{
    ApiError, AppInfo, ExecOutput, ExecRequest, HostBackend, HttpMethod, HttpRequest, HttpResponse,
    SettingValue, UiReply, UiRequest, WebPage, WebRequest, WebWindow, WriteRun,
};
use client_plugin_host::exec::{
    EXEC_TIMEOUT, MAX_STDERR_BYTES, MAX_STDOUT_BYTES, run_process_with_path,
};
use client_plugin_host::manifest::{Manifest, PluginId};
use client_plugin_view::ViewId;
use domain::SecretText;
use futures::future::BoxFuture;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use settings::PluginsSettings;
use url::{Host, Url};

use super::exec::ExecResolver;
use super::secrets::Secrets;
use super::ui::{OpenUrlHosts, ScopedUi, StopGuard, UiSink};
use components::plugin_images::PluginPicture;

/// `User-Agent` of every plugin request; the plugin id is appended.
const USER_AGENT: &str = "Parla-Plugin";

/// Lets the app cancel what one plugin has in flight (the Cancel button of a
/// slow panel). A request registers when it starts; [`Self::cancel`] wakes the
/// ones registered so far, so a request started later is unaffected. Nothing
/// polls: each waiter is a one-shot channel, dropped with its request.
#[derive(Clone, Default)]
pub struct CancelSignal(Arc<CancelState>);

#[derive(Default)]
struct CancelState {
    waiting: std::sync::Mutex<Vec<futures::channel::oneshot::Sender<()>>>,
    /// Counts the cancels, so a batch can tell that one ran while a request
    /// of it was still queued.
    epoch: std::sync::atomic::AtomicU64,
}

impl CancelSignal {
    /// How many times [`Self::cancel`] ran.
    pub fn epoch(&self) -> u64 {
        self.0.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Cancels every request that started before this call.
    pub fn cancel(&self) {
        self.0
            .epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let waiting = std::mem::take(&mut *self.lock());
        for tx in waiting {
            let _ = tx.send(());
        }
    }

    /// Registers a request now; resolves when [`Self::cancel`] runs later
    /// and never if it does not.
    fn watch(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        let (tx, rx) = futures::channel::oneshot::channel();
        {
            let mut waiting = self.lock();
            // Requests that finished dropped their receiver: the list stays
            // as long as the requests in flight.
            waiting.retain(|tx| !tx.is_canceled());
            waiting.push(tx);
        }
        async move {
            if rx.await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<futures::channel::oneshot::Sender<()>>> {
        self.0
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// One HTTP request, from [`AppBackend`] to the network (or a test script).
pub trait Transport: Send + Sync + 'static {
    fn fetch<'a>(
        &'a self,
        plugin: &str,
        request: HttpRequest,
        max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>>;
}

/// The real transport: one shared `reqwest::Client`, no cookies, no
/// redirects, the workspace's proxy and trust-store defaults, and a DNS
/// resolver that only hands out public addresses.
pub struct HttpTransport {
    client: reqwest::Client,
}

impl HttpTransport {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            // The host follows redirects itself, checking every new host
            // against the grant; this client never does.
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            // `true` is cancelled by neither side; the request's own timeout
            // bounds the whole exchange (`HttpRequest::timeout_ms`).
            .dns_resolver(PublicResolver)
            .build()
            .expect("static client configuration is valid");
        Self { client }
    }
}

impl Default for HttpTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl Transport for HttpTransport {
    fn fetch<'a>(
        &'a self,
        plugin: &str,
        request: HttpRequest,
        max_body: usize,
    ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
        let plugin = plugin.to_owned();
        Box::pin(async move {
            let url = Url::parse(&request.url).map_err(|_| ApiError::Invalid("url".to_owned()))?;
            if url.scheme() != "https" {
                return Err(ApiError::Invalid("https".to_owned()));
            }
            let client = &self.client;
            let mut builder = match request.method {
                HttpMethod::Get => client.get(url),
                HttpMethod::Head => client.head(url),
                HttpMethod::Post => client.post(url),
                HttpMethod::Put => client.put(url),
                HttpMethod::Patch => client.patch(url),
                HttpMethod::Delete => client.delete(url),
            };
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let builder = builder
                .header(
                    reqwest::header::USER_AGENT,
                    format!("{USER_AGENT}/{}", plugin),
                )
                .timeout(Duration::from_millis(u64::from(request.timeout_ms.max(1))));
            let response = builder.send().await.map_err(transport_error)?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_owned(),
                        value.to_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            if response
                .content_length()
                .is_some_and(|len| len > max_body as u64)
            {
                return Err(ApiError::Limit("response body".to_owned()));
            }
            let mut body = Vec::new();
            let mut response = response;
            while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
                if body.len() + chunk.len() > max_body {
                    return Err(ApiError::Limit("response body".to_owned()));
                }
                body.extend_from_slice(&chunk);
            }
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        })
    }
}

/// A failed exchange: offline when the name did not resolve or the connection
/// timed out or failed, otherwise a generic failure. The URL is always
/// dropped: it may carry the API key.
fn transport_error(e: reqwest::Error) -> ApiError {
    if e.is_timeout() || e.is_connect() || e.is_dns() {
        ApiError::Offline
    } else {
        ApiError::Failed(e.without_url().to_string())
    }
}

/// Resolves a manifest host and refuses every non-public address. A host
/// that resolves to any loopback, link-local or private address fails, so a
/// rebound name never reaches the network.
#[derive(Clone, Copy, Debug, Default)]
pub struct PublicResolver;

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let looked = tokio::task::spawn_blocking(move || {
                use std::net::ToSocketAddrs as _;
                (host.as_str(), 0u16).to_socket_addrs().map(|addrs| {
                    let mut out = Vec::new();
                    for addr in addrs {
                        if public_address(addr.ip()) {
                            out.push(addr);
                        }
                    }
                    out
                })
            })
            .await;
            let error = |text: &str| -> Box<dyn std::error::Error + Send + Sync> { text.into() };
            let addrs = match looked {
                Ok(Ok(addrs)) => addrs,
                Ok(Err(_)) | Err(_) => return Err(error("the plugin host did not resolve")),
            };
            if addrs.is_empty() {
                return Err(error("the plugin host resolves to a non-public address"));
            }
            let addrs: Addrs = Box::new(addrs.into_iter());
            Ok(addrs)
        })
    }
}

/// Whether `ip` is a public unicast address a plugin may talk to. Loopback,
/// link-local, private, carrier-grade NAT, multicast, unspecified, broadcast,
/// reserved and documentation ranges are refused.
pub fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_ipv4(v4),
        IpAddr::V6(v6) => public_ipv6(v6),
    }
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        // 0.0.0.0/8 "this network", 100.64/10 carrier-grade NAT,
        // 198.18/15 benchmarking, 240/4 reserved.
        || a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (18..=19).contains(&b))
        || a >= 240
        // 192.0.0.0/24 and 192.0.0.0/29 are not all documentation, but none
        // of them is a service a GIF provider uses.
        || (a == 192 && b == 0 && c == 0))
}

fn public_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return public_ipv4(v4);
    }
    let segments = ip.segments();
    // fc00::/7 unique local, fe80::/10 link-local.
    !((segments[0] & 0xfe00) == 0xfc00 || (segments[0] & 0xffc0) == 0xfe80)
}

/// The host backend of one plugin instance.
pub struct AppBackend {
    manifest: Arc<Manifest>,
    info: AppInfo,
    transport: Arc<dyn Transport>,
    secrets: Arc<dyn Secrets>,
    plugins: PluginsSettings,
    exec: Arc<ExecResolver>,
    ui: Arc<dyn UiSink>,
    /// The app's sink, before it is scoped to this plugin.
    raw_ui: Arc<dyn UiSink>,
    /// The stop generation this instance was made in: once the plugin
    /// stops, its panels cannot open and no write it asked for runs.
    guard: StopGuard,
    /// Who asks the user before a write runs; without one no write runs.
    confirmer: Option<Arc<dyn write_confirm::Confirmer>>,
    /// Cancels this plugin's requests in flight (the panel's Cancel).
    cancel: CancelSignal,
}

impl AppBackend {
    pub fn new(
        manifest: Arc<Manifest>,
        transport: Arc<dyn Transport>,
        secrets: Arc<dyn Secrets>,
        plugins: PluginsSettings,
        info: AppInfo,
        exec: Arc<ExecResolver>,
        ui: Arc<dyn UiSink>,
    ) -> Self {
        // The manifest is installed with the instance: scope its UI calls
        // here so no button can open a page the plugin did not declare.
        let raw_ui = ui.clone();
        let ui: Arc<dyn UiSink> =
            Arc::new(ScopedUi::new(ui, OpenUrlHosts::from_manifest(&manifest)));
        Self {
            manifest,
            info,
            transport,
            secrets,
            plugins,
            exec,
            ui,
            raw_ui,
            guard: StopGuard::default(),
            confirmer: None,
            cancel: CancelSignal::default(),
        }
    }

    /// The signal the app uses to cancel this plugin's requests in flight;
    /// shared by every instance of the plugin.
    pub fn with_cancel(mut self, cancel: CancelSignal) -> Self {
        self.cancel = cancel;
        self
    }

    /// The stop generation of this instance (see [`StopGuard`]). Without
    /// one (the default) the backend never goes stale.
    pub fn with_guard(mut self, guard: StopGuard) -> Self {
        self.ui = Arc::new(
            ScopedUi::new(
                self.raw_ui.clone(),
                OpenUrlHosts::from_manifest(&self.manifest),
            )
            .with_guard(guard.clone()),
        );
        self.guard = guard;
        self
    }

    /// Who asks the user before a write runs. Without one (the default)
    /// every write is refused.
    pub fn with_confirmer(mut self, confirmer: Option<Arc<dyn write_confirm::Confirmer>>) -> Self {
        self.confirmer = confirmer;
        self
    }

    /// The plugin as the confirmation names it.
    fn requester(&self) -> write_confirm::Requester {
        let id = self.manifest.id.as_str();
        let name = match (&self.manifest.name, super::official::get(id)) {
            (client_plugin_host::manifest::LocalisedText::Literal(name), _) => name.clone(),
            (_, Some(official)) => official.title.to_owned(),
            _ => id.to_owned(),
        };
        write_confirm::Requester::Plugin {
            id: Arc::from(id),
            name: Arc::from(name),
            // The official packages are downloaded and checksum-verified.
            source: write_confirm::PluginSource::Registry,
        }
    }

    /// The manifest grant's hosts, checked again here before the transport
    /// sees anything.
    fn host_allowed(&self, host: &str) -> bool {
        self.manifest
            .capabilities
            .network
            .iter()
            .any(|h| h.matches(host))
    }
}

impl HostBackend for AppBackend {
    fn app_info(&self) -> AppInfo {
        self.info.clone()
    }

    fn denied(&self, plugin: &PluginId, what: &str) {
        self.ui.denied(plugin.as_str(), what);
    }

    fn cancel_epoch(&self) -> u64 {
        self.cancel.epoch()
    }

    fn http_fetch(
        &self,
        _plugin: &PluginId,
        request: HttpRequest,
        max_body: usize,
    ) -> BoxFuture<'_, Result<HttpResponse, ApiError>> {
        // Registered when the call is made: Cancel reaches requests started
        // before it, not later ones. Only reads: a write that was sent may
        // have taken effect, so Cancel never abandons one.
        let cancelled: BoxFuture<'static, ()> =
            if matches!(request.method, HttpMethod::Get | HttpMethod::Head) {
                Box::pin(self.cancel.watch())
            } else {
                Box::pin(std::future::pending())
            };
        Box::pin(async move {
            let url = Url::parse(&request.url).map_err(|_| ApiError::Invalid("url".to_owned()))?;
            if url.scheme() != "https" {
                return Err(ApiError::Invalid("https".to_owned()));
            }
            let host = match url.host() {
                Some(Host::Domain(host)) => host.to_owned(),
                _ => return Err(ApiError::Denied("network".to_owned())),
            };
            if !self.host_allowed(&host) {
                return Err(ApiError::Denied(format!("network: {host}")));
            }
            let fetch = self
                .transport
                .fetch(self.manifest.id.as_str(), request, max_body);
            let response = match futures::future::select(fetch, cancelled).await {
                futures::future::Either::Left((response, _)) => response?,
                futures::future::Either::Right(_) => return Err(ApiError::Cancelled),
            };
            if response.body.len() > max_body {
                return Err(ApiError::Limit("response body".to_owned()));
            }
            Ok(response)
        })
    }

    fn secret_get(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<String>, ApiError>> {
        let secrets = self.secrets.clone();
        let (plugin, key) = (plugin.as_str().to_owned(), key.to_owned());
        Box::pin(async move {
            let seen = secrets.get(&plugin, &key).await.map_err(ApiError::Failed)?;
            Ok(seen.map(|value| value.expose().to_owned()))
        })
    }

    fn secret_set(
        &self,
        plugin: &PluginId,
        key: &str,
        value: &str,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let secrets = self.secrets.clone();
        let (plugin, key) = (plugin.as_str().to_owned(), key.to_owned());
        let value = SecretText::new(value);
        Box::pin(async move {
            secrets
                .set(&plugin, &key, value)
                .await
                .map_err(ApiError::Failed)
        })
    }

    fn secret_delete(&self, plugin: &PluginId, key: &str) -> BoxFuture<'_, Result<(), ApiError>> {
        let secrets = self.secrets.clone();
        let (plugin, key) = (plugin.as_str().to_owned(), key.to_owned());
        Box::pin(async move {
            secrets
                .delete(&plugin, &key)
                .await
                .map_err(ApiError::Failed)
        })
    }

    fn secret_keys(&self, plugin: &PluginId) -> BoxFuture<'_, Result<Vec<String>, ApiError>> {
        let secrets = self.secrets.clone();
        let plugin = plugin.as_str().to_owned();
        Box::pin(async move { secrets.keys(&plugin).await.map_err(ApiError::Failed) })
    }

    fn setting(
        &self,
        plugin: &PluginId,
        key: &str,
    ) -> BoxFuture<'_, Result<Option<SettingValue>, ApiError>> {
        let value = self
            .plugins
            .entry(plugin.as_str())
            .and_then(|entry| entry.config.get(key))
            .and_then(setting_value);
        Box::pin(async move { Ok(value) })
    }

    fn exec_resolve(&self, plugin: &PluginId, program: &str) -> Option<std::path::PathBuf> {
        self.exec.resolve(plugin.as_str(), program)
    }

    /// The app's own confirmation window, for every write: nothing is
    /// remembered. No answer within [`write_confirm::CONFIRM_TIMEOUT`] is a
    /// no (dropping the wait closes the window).
    fn exec_confirm(
        &self,
        plugin: &PluginId,
        write: WriteRun,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let plugin = plugin.as_str().to_owned();
        let summary = exec_summary(&write.program, &write.args);
        if let Err(e) = self.guard.check() {
            return Box::pin(async move { Err(e) });
        }
        let Some(confirmer) = self.confirmer.clone() else {
            app_core::log::warn(&exec_log_line(&plugin, &summary, "no confirmer", 0));
            return Box::pin(async {
                Err(ApiError::Denied(
                    "exec: nobody to confirm the write".to_owned(),
                ))
            });
        };
        let request = write_confirm::WriteRequest::command(
            self.requester(),
            &write.program,
            &write.args,
            write.text.as_deref(),
        );
        let started = Instant::now();
        let guard = self.guard.clone();
        let live: write_confirm::Liveness = {
            let guard = guard.clone();
            Arc::new(move || guard.is_live())
        };
        Box::pin(async move {
            let answer = tokio::time::timeout(
                write_confirm::CONFIRM_TIMEOUT,
                confirmer.confirm_while(request, live),
            )
            .await;
            match answer {
                // An approval that arrives after the plugin stopped is void.
                Ok(write_confirm::Confirmation::Approved { .. }) => guard.check(),
                _ => {
                    app_core::log::warn(&exec_log_line(
                        &plugin,
                        &summary,
                        "declined",
                        started.elapsed().as_millis(),
                    ));
                    Err(ApiError::Cancelled)
                }
            }
        })
    }

    fn exec_run(
        &self,
        plugin: &PluginId,
        request: ExecRequest,
    ) -> BoxFuture<'_, Result<ExecOutput, ApiError>> {
        let path = self.exec.path();
        let plugin = plugin.as_str().to_owned();
        let summary = exec_summary(&request.program, &request.args);
        let write = is_write(&self.manifest, &request.program, &request.args);
        let started = Instant::now();
        let guard = self.guard.clone();
        Box::pin(async move {
            // Last look before the program starts: a plugin that stopped
            // (disabled, uninstalled, regranted, crashed) runs nothing, not
            // even a write the user had already approved.
            guard.check()?;
            let result = run_process_with_path(
                request,
                client_plugin_host::exec::ExecLimits {
                    timeout: EXEC_TIMEOUT,
                    max_stdout: MAX_STDOUT_BYTES,
                    max_stderr: MAX_STDERR_BYTES,
                },
                Some(&path),
            )
            .await;
            let outcome = match &result {
                Ok(output) => format!("exit {}", output.exit_code),
                Err(e) => exec_error_kind(e).to_owned(),
            };
            app_core::log::warn(&exec_log_line(
                &plugin,
                &summary,
                &outcome,
                started.elapsed().as_millis(),
            ));
            // Something changed where the plugin reads from: what the app
            // cached from it is stale.
            if write && result.as_ref().is_ok_and(|output| output.exit_code == 0) {
                self.ui.wrote(&plugin);
            }
            result
        })
    }

    fn ui(
        &self,
        plugin: &PluginId,
        request: UiRequest,
    ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        if let UiRequest::SetImage {
            view,
            key,
            format,
            bytes,
        } = request
        {
            // Decoded on the blocking pool, not in the host-call future and
            // not on the UI thread; only the finished picture hops to it.
            let plugin = plugin.as_str().to_owned();
            return Box::pin(async move {
                let picture = tokio::task::spawn_blocking(move || decode_picture(format, &bytes))
                    .await
                    .map_err(|_| ApiError::Cancelled)??;
                self.ui
                    .set_image(&plugin, view, key, picture, StopGuard::default())
                    .await
            });
        }
        self.ui.call(plugin.as_str(), request)
    }

    fn web_available(&self) -> bool {
        super::web::web_available()
    }

    fn web_open_panel(
        &self,
        plugin: &PluginId,
        panel_id: String,
        page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        self.web_call(plugin, WebRequest::OpenPanel { panel_id, page })
    }

    fn web_open_window(
        &self,
        plugin: &PluginId,
        window: WebWindow,
        page: WebPage,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        self.web_call(plugin, WebRequest::OpenWindow { window, page })
    }

    fn web_navigate(
        &self,
        plugin: &PluginId,
        view: ViewId,
        url: String,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let answer = self.ui.web(
            plugin.as_str(),
            WebRequest::Navigate { view, url },
            self.guard.clone(),
        );
        Box::pin(async move { answer.await.map(|_| ()) })
    }
}

impl AppBackend {
    /// An open call: the app answers with the new view's id.
    fn web_call(
        &self,
        plugin: &PluginId,
        request: WebRequest,
    ) -> BoxFuture<'_, Result<ViewId, ApiError>> {
        let answer = self.ui.web(plugin.as_str(), request, self.guard.clone());
        Box::pin(async move {
            match answer.await? {
                UiReply::View(view) => Ok(view),
                UiReply::Done => Err(ApiError::Unsupported),
            }
        })
    }
}

/// Decodes the bytes of a `ui.set-image` call into a picture to keep. Bad
/// bytes are `invalid`, a PNG past the side limit is a `limit`.
fn decode_picture(
    format: client_plugin_host::backend::ImageFormat,
    bytes: &[u8],
) -> Result<PluginPicture, ApiError> {
    use crate::plugin_image::{Encoding, PluginImageError, decode};
    use client_plugin_host::backend::ImageFormat;
    let encoding = match format {
        ImageFormat::Png => Encoding::Png,
        ImageFormat::Svg => Encoding::Svg,
    };
    match decode(encoding, bytes) {
        Ok(image) => Ok(PluginPicture {
            image: image.image,
            width: image.width,
            height: image.height,
            bytes: image.bytes,
        }),
        Err(PluginImageError::TooLarge) => Err(ApiError::Limit("image".into())),
        Err(PluginImageError::Invalid) => Err(ApiError::Invalid("image".into())),
    }
}

/// Whether `args` is one of the manifest's `write` shapes for `program` and
/// none of its read shapes: a run that changes something outside Parla.
fn is_write(manifest: &Manifest, program: &str, args: &[String]) -> bool {
    let mut rules = manifest
        .capabilities
        .exec
        .iter()
        .filter(|rule| rule.program == program);
    let matches =
        |shapes: &[client_plugin_host::manifest::ArgShape]| shapes.iter().any(|s| s.matches(args));
    rules.clone().any(|rule| matches(&rule.write)) && !rules.any(|rule| matches(&rule.allow))
}

/// One log line per run: who ran what safe prefix, how it ended and how
/// long it took. No output, no full argv and no path reach the log.
fn exec_log_line(plugin: &str, summary: &str, outcome: &str, ms: u128) -> String {
    format!("plugin exec: {plugin} {summary} {outcome} {ms}ms")
}

/// The program and at most two subcommand words safe to put in a log:
/// arguments carrying a repo, URL, number or flag are the user's data.
fn exec_summary(program: &str, args: &[String]) -> String {
    let mut words = vec![program.to_owned()];
    for arg in args.iter().take(2) {
        if arg.is_empty() || !arg.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            break;
        }
        words.push(arg.clone());
    }
    words.join(" ")
}

/// A failure's kind only: its detail may name a path or an argument.
fn exec_error_kind(e: &ApiError) -> &'static str {
    match e {
        ApiError::Denied(_) => "denied",
        ApiError::Unsupported => "unsupported",
        ApiError::NotFound => "not found",
        ApiError::Limit(_) => "limit",
        ApiError::Invalid(_) => "invalid",
        ApiError::Offline => "offline",
        ApiError::Cancelled => "cancelled",
        ApiError::Failed(_) => "failed",
    }
}

/// One `plugins.<id>.config` JSON value as the host's variant.
fn setting_value(value: &serde_json::Value) -> Option<SettingValue> {
    match value {
        serde_json::Value::Bool(on) => Some(SettingValue::Toggle(*on)),
        serde_json::Value::Number(n) => n.as_f64().map(SettingValue::Number),
        serde_json::Value::String(text) => Some(SettingValue::Text(text.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::str::FromStr as _;

    fn ip(s: &str) -> IpAddr {
        IpAddr::from_str(s).unwrap()
    }

    #[test]
    fn loopback_link_local_and_private_addresses_are_refused() {
        for text in [
            "127.0.0.1",
            "127.10.0.9",
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "198.18.0.1",
            "192.0.2.1",
            "240.0.0.1",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "fc00::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
        ] {
            assert!(!public_address(ip(text)), "{text}");
        }
    }

    #[test]
    fn exec_log_line_keeps_only_subcommand_words() {
        let request = |args: &[&str]| ExecRequest {
            program: "gh".to_owned(),
            path: PathBuf::from("/usr/local/bin/gh"),
            args: args.iter().map(|s| (*s).to_owned()).collect(),
        };
        let pr = request(&[
            "pr",
            "view",
            "385",
            "-R",
            "northwind/parla",
            "--json",
            "title",
        ]);
        let line = exec_log_line("github", &exec_summary(&pr.program, &pr.args), "exit 0", 12);
        assert_eq!(line, "plugin exec: github gh pr view exit 0 12ms");
        for data in [
            "385",
            "-R",
            "northwind/parla",
            "--json",
            "/usr/local/bin/gh",
        ] {
            assert!(!line.contains(data), "log line: {line}");
        }
        let api = request(&["api", "repos/northwind/parla/commits/abc"]);
        assert_eq!(
            exec_log_line(
                "github",
                &exec_summary(&api.program, &api.args),
                "exit 1",
                7,
            ),
            "plugin exec: github gh api exit 1 7ms"
        );
        assert_eq!(
            exec_error_kind(&ApiError::Limit("exec time".into())),
            "limit"
        );
        assert_eq!(exec_error_kind(&ApiError::Offline), "offline");
    }

    #[test]
    fn exec_log_line_never_holds_what_a_write_posts() {
        let body = "--body=LGTM, see https://code.example.test/a?b#c";
        for (args, wanted) in [
            (
                vec!["pr", "comment", "385", "-R", "northwind/parla", body],
                "plugin exec: github gh pr comment exit 0 9ms",
            ),
            (
                vec!["pr", "review", "385", "-R", "northwind/parla", "--approve"],
                "plugin exec: github gh pr review exit 0 9ms",
            ),
            (
                vec![
                    "pr",
                    "review",
                    "385",
                    "-R",
                    "northwind/parla",
                    "--approve",
                    body,
                ],
                "plugin exec: github gh pr review exit 0 9ms",
            ),
            (
                vec![
                    "pr",
                    "review",
                    "385",
                    "-R",
                    "northwind/parla",
                    "--request-changes",
                    body,
                ],
                "plugin exec: github gh pr review exit 0 9ms",
            ),
        ] {
            let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
            let line = exec_log_line("github", &exec_summary("gh", &args), "exit 0", 9);
            assert_eq!(line, wanted);
            for data in [
                "LGTM",
                "body",
                "code.example.test",
                "385",
                "northwind",
                "approve",
                "request-changes",
            ] {
                assert!(!line.contains(data), "log line: {line}");
            }
        }
    }

    #[test]
    fn only_a_write_shape_is_a_write() {
        let manifest = client_plugin_host::manifest::parse(
            r#"id = "writer"
name = "Writer"
version = "0.1.0"
api = "0.2"

[[capabilities.exec]]
program = "gh"
allow = [["pr", "view", "*"], ["pr", "review", "*", "--approve"]]
write = [["pr", "comment", "*", "--body=**"], ["pr", "review", "*", "--approve"]]
"#,
            client_plugin_host::manifest::ManifestSource::Package,
        )
        .expect("a valid manifest");
        let is = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            is_write(&manifest, "gh", &args)
        };
        assert!(is(&["pr", "comment", "1", "--body=hi?"]));
        assert!(!is(&["pr", "view", "1"]));
        assert!(!is(&["pr", "merge", "1"]));
        // A shape that is also a read is no write.
        assert!(!is(&["pr", "review", "1", "--approve"]));
        let args = vec![
            "pr".to_owned(),
            "comment".to_owned(),
            "1".to_owned(),
            "--body=x".to_owned(),
        ];
        assert!(!is_write(&manifest, "git", &args));
    }

    // ----------------------------------------------------- stopped plugins

    use crate::ui::StopGen;
    use client_plugin_host::backend::{Appearance, Density};

    struct NoNet;

    impl Transport for NoNet {
        fn fetch<'a>(
            &'a self,
            _plugin: &str,
            _request: HttpRequest,
            _max_body: usize,
        ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
            Box::pin(async { Err(ApiError::Offline) })
        }
    }

    /// Counts the `ui` calls it receives.
    #[derive(Default)]
    struct CountingUi(std::sync::atomic::AtomicUsize);

    impl UiSink for CountingUi {
        fn call(
            &self,
            _plugin: &str,
            _request: UiRequest,
        ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async { Ok(UiReply::Done) })
        }
    }

    /// Approves every write; `stop` runs while the prompt is "open".
    struct Approves {
        asked: std::sync::atomic::AtomicUsize,
        stop: Option<StopGen>,
    }

    impl write_confirm::Confirmer for Approves {
        fn confirm(
            &self,
            _req: write_confirm::WriteRequest,
        ) -> BoxFuture<'static, write_confirm::Confirmation> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if let Some(stop) = &self.stop {
                stop.bump();
            }
            Box::pin(async { write_confirm::Confirmation::Approved { remember: false } })
        }
    }

    fn stoppable(
        generation: &StopGen,
        ui: Arc<dyn UiSink>,
        stop_while_asking: bool,
    ) -> (AppBackend, Arc<Approves>) {
        let manifest = Arc::new(
            client_plugin_host::manifest::parse(
                "id = \"writer\"\nname = \"Writer\"\nversion = \"0.1.0\"\napi = \"0.2\"\n",
                client_plugin_host::manifest::ManifestSource::Package,
            )
            .expect("a valid manifest"),
        );
        let confirmer = Arc::new(Approves {
            asked: Default::default(),
            stop: stop_while_asking.then(|| generation.clone()),
        });
        let backend = AppBackend::new(
            manifest,
            Arc::new(NoNet),
            Arc::new(crate::secrets::MemorySecrets::new()),
            PluginsSettings::default(),
            AppInfo {
                app_version: "0".into(),
                platform: "test".into(),
                locale: "en".into(),
                appearance: Appearance::Light,
                density: Density::Cozy,
            },
            Arc::new(ExecResolver::new("settings.json")),
            ui,
        )
        .with_confirmer(Some(confirmer.clone()))
        .with_guard(generation.guard());
        (backend, confirmer)
    }

    fn write_run() -> WriteRun {
        WriteRun {
            program: "gh".into(),
            args: vec!["pr".into(), "comment".into()],
            text: Some("hi".into()),
        }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    fn id() -> PluginId {
        PluginId::parse("writer").unwrap()
    }

    /// A transport whose first request hangs until dropped and whose later
    /// ones answer at once.
    struct HangsOnce(std::sync::atomic::AtomicUsize);

    impl Transport for HangsOnce {
        fn fetch<'a>(
            &'a self,
            _plugin: &str,
            _request: HttpRequest,
            _max_body: usize,
        ) -> BoxFuture<'a, Result<HttpResponse, ApiError>> {
            let first = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            Box::pin(async move {
                if first {
                    std::future::pending::<()>().await;
                }
                Ok(HttpResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: Vec::new(),
                })
            })
        }
    }

    fn get() -> HttpRequest {
        HttpRequest {
            method: HttpMethod::Get,
            url: "https://api.example.test/x".into(),
            headers: Vec::new(),
            body: None,
            timeout_ms: 1000,
        }
    }

    #[test]
    fn cancel_ends_a_hanging_fetch_and_a_later_fetch_is_unaffected() {
        let manifest = Arc::new(
            client_plugin_host::manifest::parse(
                "id = \"writer\"\nname = \"Writer\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\
                 [capabilities]\nnetwork = [\"api.example.test\"]\n",
                client_plugin_host::manifest::ManifestSource::Package,
            )
            .expect("a valid manifest"),
        );
        let cancel = CancelSignal::default();
        let backend = AppBackend::new(
            manifest,
            Arc::new(HangsOnce(Default::default())),
            Arc::new(crate::secrets::MemorySecrets::new()),
            PluginsSettings::default(),
            AppInfo {
                app_version: "0".into(),
                platform: "test".into(),
                locale: "en".into(),
                appearance: Appearance::Light,
                density: Density::Cozy,
            },
            Arc::new(ExecResolver::new("settings.json")),
            Arc::new(CountingUi::default()),
        )
        .with_cancel(cancel.clone());
        rt().block_on(async {
            let hanging = backend.http_fetch(&id(), get(), 1024);
            let canceller = async {
                tokio::task::yield_now().await;
                cancel.cancel();
            };
            let (answer, ()) = futures::join!(hanging, canceller);
            assert_eq!(answer, Err(ApiError::Cancelled));
            // Started after the cancel: not affected by it.
            assert!(backend.http_fetch(&id(), get(), 1024).await.is_ok());
        });
    }

    #[test]
    fn cancel_does_not_abort_a_write_and_bumps_the_epoch() {
        let manifest = Arc::new(
            client_plugin_host::manifest::parse(
                "id = \"writer\"\nname = \"Writer\"\nversion = \"0.1.0\"\napi = \"0.2\"\n\
                 [capabilities]\nnetwork = [\"api.example.test\"]\n",
                client_plugin_host::manifest::ManifestSource::Package,
            )
            .expect("a valid manifest"),
        );
        let cancel = CancelSignal::default();
        let backend = AppBackend::new(
            manifest,
            Arc::new(HangsOnce(Default::default())),
            Arc::new(crate::secrets::MemorySecrets::new()),
            PluginsSettings::default(),
            AppInfo {
                app_version: "0".into(),
                platform: "test".into(),
                locale: "en".into(),
                appearance: Appearance::Light,
                density: Density::Cozy,
            },
            Arc::new(ExecResolver::new("settings.json")),
            Arc::new(CountingUi::default()),
        )
        .with_cancel(cancel.clone());
        let before = backend.cancel_epoch();
        let post = HttpRequest {
            method: HttpMethod::Post,
            body: Some(b"{}".to_vec()),
            ..get()
        };
        rt().block_on(async {
            // The first request hangs; Cancel must leave a write alone.
            use futures::FutureExt as _;
            let mut write = std::pin::pin!(backend.http_fetch(&id(), post, 1024));
            let canceller = async {
                tokio::task::yield_now().await;
                cancel.cancel();
            };
            let mut canceller = std::pin::pin!(canceller);
            // Drive both until the cancel ran.
            loop {
                if write.as_mut().now_or_never().is_some() {
                    panic!("the write ended");
                }
                if canceller.as_mut().now_or_never().is_some() {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert!(
                write.as_mut().now_or_never().is_none(),
                "the write was still in flight after Cancel"
            );
        });
        assert_ne!(backend.cancel_epoch(), before, "Cancel moves the epoch");
    }

    #[test]
    fn a_late_open_panel_and_a_late_confirm_after_stop_are_refused() {
        let generation = StopGen::default();
        let ui = Arc::new(CountingUi::default());
        let (backend, confirmer) = stoppable(&generation, ui.clone(), false);
        let open = || UiRequest::OpenPanel {
            panel_id: "p".into(),
            tree: client_plugin_view::ViewTree {
                nodes: vec![],
                header: None,
            },
        };
        rt().block_on(async {
            assert!(backend.ui(&id(), open()).await.is_ok());
            generation.bump();
            assert_eq!(backend.ui(&id(), open()).await, Err(ApiError::Cancelled));
            assert_eq!(
                backend.exec_confirm(&id(), write_run()).await,
                Err(ApiError::Cancelled)
            );
        });
        assert_eq!(ui.0.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            confirmer.asked.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "nobody is asked on behalf of a stopped plugin"
        );
    }

    #[test]
    fn an_approval_that_lands_after_the_stop_is_void() {
        let generation = StopGen::default();
        let (backend, confirmer) = stoppable(&generation, Arc::<CountingUi>::default(), true);
        let answer = rt().block_on(backend.exec_confirm(&id(), write_run()));
        assert_eq!(answer, Err(ApiError::Cancelled));
        assert_eq!(confirmer.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn an_approved_write_does_not_run_once_the_plugin_stopped() {
        let generation = StopGen::default();
        let (backend, _) = stoppable(&generation, Arc::<CountingUi>::default(), false);
        let request = || ExecRequest {
            program: "gh".into(),
            path: PathBuf::from("/definitely/not/a/program"),
            args: vec!["pr".into(), "comment".into()],
        };
        rt().block_on(async {
            assert_eq!(backend.exec_confirm(&id(), write_run()).await, Ok(()));
            generation.bump();
            // Refused before any process is started: a spawn of this path
            // would fail differently.
            assert_eq!(
                backend.exec_run(&id(), request()).await,
                Err(ApiError::Cancelled)
            );
        });
    }

    #[test]
    fn a_re_enabled_plugin_asks_and_runs_again() {
        let generation = StopGen::default();
        generation.bump();
        // The instance made after the stop has a guard of the new generation.
        let (backend, confirmer) = stoppable(&generation, Arc::<CountingUi>::default(), false);
        assert_eq!(
            rt().block_on(backend.exec_confirm(&id(), write_run())),
            Ok(())
        );
        assert_eq!(confirmer.asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn public_addresses_pass() {
        for text in [
            "8.8.8.8",
            "1.1.1.1",
            "140.82.121.3",
            "172.15.0.1",
            "172.32.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(public_address(ip(text)), "{text}");
        }
    }

    /// Records the `web` calls it gets and answers an open with a view.
    #[derive(Default)]
    struct WebUi(std::sync::Mutex<Vec<(String, WebRequest)>>);

    impl UiSink for WebUi {
        fn call(
            &self,
            _plugin: &str,
            _request: UiRequest,
        ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
            Box::pin(async { Ok(UiReply::Done) })
        }

        fn web(
            &self,
            plugin: &str,
            request: WebRequest,
            guard: StopGuard,
        ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
            let stale = guard.check();
            let reply = match &request {
                WebRequest::Navigate { .. } => UiReply::Done,
                _ => UiReply::View(format!("{plugin}:web")),
            };
            self.0.lock().unwrap().push((plugin.to_owned(), request));
            Box::pin(async move { stale.map(|()| reply) })
        }
    }

    fn web_backend(generation: &StopGen, ui: Arc<WebUi>) -> AppBackend {
        let manifest = Arc::new(
            client_plugin_host::manifest::parse(
                "id = \"writer\"\nname = \"Writer\"\nversion = \"0.1.0\"\napi = \"0.2\"\n",
                client_plugin_host::manifest::ManifestSource::Package,
            )
            .expect("a valid manifest"),
        );
        AppBackend::new(
            manifest,
            Arc::new(NoNet),
            Arc::new(crate::secrets::MemorySecrets::new()),
            PluginsSettings::default(),
            AppInfo {
                app_version: "0".into(),
                platform: "test".into(),
                locale: "en".into(),
                appearance: Appearance::Light,
                density: Density::Cozy,
            },
            Arc::new(ExecResolver::new("settings.json")),
            ui,
        )
        .with_guard(generation.guard())
    }

    fn page() -> WebPage {
        WebPage {
            url: "https://example.test/".into(),
            title: "Page".into(),
            header: None,
        }
    }

    #[test]
    fn web_calls_reach_the_ui_and_a_stopped_plugin_is_refused() {
        let generation = StopGen::default();
        let ui = Arc::new(WebUi::default());
        let backend = web_backend(&generation, ui.clone());
        assert_eq!(backend.web_available(), super::super::web::web_available());
        rt().block_on(async {
            let view = backend
                .web_open_panel(&id(), "p".into(), page())
                .await
                .unwrap();
            assert_eq!(view, "writer:web");
            let window = WebWindow {
                title: "W".into(),
                width: Some(800),
                height: None,
            };
            assert!(backend.web_open_window(&id(), window, page()).await.is_ok());
            assert!(
                backend
                    .web_navigate(&id(), view, "https://example.test/x".into())
                    .await
                    .is_ok()
            );
            generation.bump();
            assert_eq!(
                backend.web_open_panel(&id(), "p".into(), page()).await,
                Err(ApiError::Cancelled)
            );
        });
        let seen = ui.0.lock().unwrap();
        assert!(matches!(seen[0].1, WebRequest::OpenPanel { .. }));
        assert!(matches!(seen[1].1, WebRequest::OpenWindow { .. }));
        assert!(matches!(seen[2].1, WebRequest::Navigate { .. }));
    }

    /// Records the pictures `set-image` hands to the UI.
    #[derive(Default)]
    struct ImageUi(std::sync::Mutex<Vec<(String, String, u32, u32)>>);

    impl UiSink for ImageUi {
        fn call(
            &self,
            _plugin: &str,
            _request: UiRequest,
        ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
            Box::pin(async { Err(ApiError::Unsupported) })
        }

        fn set_image(
            &self,
            _plugin: &str,
            view: client_plugin_view::ViewId,
            key: String,
            picture: PluginPicture,
            _guard: StopGuard,
        ) -> BoxFuture<'_, Result<UiReply, ApiError>> {
            self.0
                .lock()
                .unwrap()
                .push((view, key, picture.width, picture.height));
            Box::pin(async { Ok(UiReply::Done) })
        }
    }

    fn set_image(bytes: &[u8]) -> UiRequest {
        UiRequest::SetImage {
            view: "writer:1".into(),
            key: "thumb".into(),
            format: client_plugin_host::backend::ImageFormat::Svg,
            bytes: bytes.to_vec(),
        }
    }

    const SVG: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="red"/></svg>"#;

    #[test]
    fn set_image_decodes_before_the_ui_and_bad_bytes_never_reach_it() {
        let generation = StopGen::default();
        let ui = Arc::new(ImageUi::default());
        let (backend, _) = stoppable(&generation, ui.clone(), false);
        rt().block_on(async {
            assert_eq!(backend.ui(&id(), set_image(SVG)).await, Ok(UiReply::Done));
            assert!(matches!(
                backend.ui(&id(), set_image(b"not an image")).await,
                Err(ApiError::Invalid(_))
            ));
            generation.bump();
            assert_eq!(
                backend.ui(&id(), set_image(SVG)).await,
                Err(ApiError::Cancelled)
            );
        });
        let seen = ui.0.lock().unwrap();
        assert_eq!(*seen, [("writer:1".into(), "thumb".into(), 4, 2)]);
    }
}
