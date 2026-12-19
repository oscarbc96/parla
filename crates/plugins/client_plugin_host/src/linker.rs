//! What a plugin may import: the
//! `parla:client-plugin` host interfaces plus the WASI interfaces every Rust std
//! guest imports (M8 A1 spike). No filesystem, no sockets, no `wasi:http`.
//! Stdin and the environment are empty, the terminal calls report no
//! terminal, and stdout and stderr go into the plugin's log.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use wasmtime::Engine;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime_wasi::cli::{IsTerminal, StdoutStream};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};
use wasmtime_wasi_io::bytes::Bytes;
use wasmtime_wasi_io::streams::{OutputStream, StreamResult};

use crate::caps::Grant;
use crate::context::{Limiter, PluginContext};
use crate::limits::MemoryLimiter;
use crate::manifest::{Manifest, PluginId};

/// Interfaces of the `parla:client-plugin` package a plugin may import. Every one
/// the `plugin` world imports is linked in [`linker`].
pub const PLUGIN_PACKAGE: &str = "parla:client-plugin/";

/// WASI 0.2 interfaces a plugin may import, without the `@version`.
pub const WASI_ALLOWED: &[&str] = &[
    "wasi:io/error",
    "wasi:io/poll",
    "wasi:io/streams",
    "wasi:clocks/monotonic-clock",
    "wasi:clocks/wall-clock",
    "wasi:random/random",
    "wasi:random/insecure",
    "wasi:random/insecure-seed",
    "wasi:cli/stdin",
    "wasi:cli/stdout",
    "wasi:cli/stderr",
    "wasi:cli/environment",
    "wasi:cli/exit",
    "wasi:cli/terminal-input",
    "wasi:cli/terminal-output",
    "wasi:cli/terminal-stdin",
    "wasi:cli/terminal-stdout",
    "wasi:cli/terminal-stderr",
];

/// Host resources (streams, pollables) one instance may hold.
pub const MAX_RESOURCES: usize = 1_000;

/// Bytes of stdout and stderr kept per instance; older output is dropped.
pub const LOG_CAPACITY: usize = 64 * 1024;

/// True when a component may import `name` (`wasi:io/poll@0.2.12`, ...).
pub fn import_allowed(name: &str) -> bool {
    if name.starts_with(PLUGIN_PACKAGE) {
        return true;
    }
    let base = name.split_once('@').map_or(name, |(base, _)| base);
    let version = name.split_once('@').map(|(_, v)| v);
    WASI_ALLOWED.contains(&base) && version.is_none_or(|v| v.starts_with("0.2."))
}

/// The first import of `component` that is not allowed.
pub fn forbidden_import(engine: &Engine, component: &Component) -> Option<String> {
    component
        .component_type()
        .imports(engine)
        .map(|(name, _)| name)
        .find(|name| !import_allowed(name))
        .map(str::to_owned)
}

/// Views one instance may own at a time; past it the oldest is forgotten
/// (the plugin can then no longer update it).
pub const MAX_OWNED_VIEWS: usize = 256;
/// Most windows one plugin has open at once.
pub const MAX_WINDOWS: usize = 2;
/// Most images (`ui.set-image`) one view holds; setting a key it has
/// replaces that image.
pub const MAX_VIEW_IMAGES: usize = 8;

/// What an instance is handling right now. The guest call entry points set
/// it; `ui.copy`, `ui.open-url` and `ui.toast` read it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handling {
    /// Nothing the user did: activation, a renderer, a hook.
    #[default]
    Background,
    /// A `refresh-after` request that came due: a view is open, but the
    /// user did nothing.
    Refresh,
    /// A view event, command or message action the user triggered.
    UserAction,
}

/// Store data of one plugin instance.
pub struct PluginState {
    wasi: WasiCtx,
    table: ResourceTable,
    pub(crate) limiter: MemoryLimiter,
    log: LogPipe,
    ctx: PluginContext,
    handling: Handling,
    /// The clock of the call in progress; a host call that waits for the
    /// user pauses it.
    clock: crate::clock::CallClock,
    /// The views this instance owns, oldest first: the ones the host handed
    /// to `render` or sent an event for, and the panels it opened.
    views: VecDeque<String>,
    /// The views of the windows this instance opened (at most
    /// [`MAX_WINDOWS`]); a window leaves the list when its view is gone.
    windows: Vec<String>,
    /// The owned views that show a web page (`web.open-panel`,
    /// `open-window`): `update` and `patch` do not apply to them. Always a
    /// subset of `views`.
    web_views: std::collections::BTreeSet<String>,
    /// The views whose progress step is set (`ui.progress`); the host clears
    /// each when the guest call that set it returns.
    progress: std::collections::BTreeSet<String>,
    /// The composer draft of the slash command in progress, if any.
    composer: Option<crate::slash::ComposerDraft>,
    /// The image keys each owned view holds (`ui.set-image`), at most
    /// [`MAX_VIEW_IMAGES`] a view; a subset of `views`.
    images: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

impl PluginState {
    /// An instance with `limiter` and the host's empty context.
    pub fn new(limiter: MemoryLimiter) -> Self {
        Self::build(PluginContext::default(), limiter)
    }

    /// An instance for `ctx`, its memory cap from the context.
    pub fn with_context(ctx: PluginContext) -> Self {
        let limiter = MemoryLimiter::new(ctx.memory_mb);
        Self::build(ctx, limiter)
    }

    fn build(ctx: PluginContext, limiter: MemoryLimiter) -> Self {
        let log = LogPipe::default();
        // Empty stdin, environment, arguments and cwd; no preopened
        // directories and no network (neither is linked anyway).
        let wasi = WasiCtxBuilder::new()
            .stdout(log.clone())
            .stderr(log.clone())
            .build();
        let mut table = ResourceTable::new();
        table.set_max_capacity(MAX_RESOURCES);
        PluginState {
            wasi,
            table,
            limiter,
            log,
            ctx,
            handling: Handling::default(),
            clock: crate::clock::CallClock::default(),
            views: VecDeque::new(),
            windows: Vec::new(),
            web_views: std::collections::BTreeSet::new(),
            progress: std::collections::BTreeSet::new(),
            composer: None,
            images: std::collections::BTreeMap::new(),
        }
    }

    /// Sets (or clears) the composer draft the `composer` host calls use.
    pub(crate) fn set_composer(&mut self, draft: Option<crate::slash::ComposerDraft>) {
        self.composer = draft;
    }

    /// Takes the composer draft out, leaving none.
    pub(crate) fn take_composer(&mut self) -> Option<crate::slash::ComposerDraft> {
        self.composer.take()
    }

    pub(crate) fn composer_mut(&mut self) -> Option<&mut crate::slash::ComposerDraft> {
        self.composer.as_mut()
    }

    pub fn limiter(&self) -> &MemoryLimiter {
        &self.limiter
    }

    /// The id, grant, manifest and backend of the instance.
    pub fn context(&self) -> &PluginContext {
        &self.ctx
    }

    pub fn plugin_id(&self) -> &PluginId {
        &self.ctx.id
    }

    pub fn grant(&self) -> &Arc<Grant> {
        &self.ctx.grant
    }

    pub fn manifest(&self) -> &Arc<Manifest> {
        &self.ctx.manifest
    }

    /// The memory cap in bytes.
    pub fn cap_bytes(&self) -> usize {
        self.limiter.cap_bytes()
    }

    pub(crate) fn http(&self) -> &Arc<Limiter> {
        &self.ctx.http
    }

    pub(crate) fn exec(&self) -> &Arc<Limiter> {
        &self.ctx.exec
    }

    pub(crate) fn exec_writes(&self) -> &Arc<Limiter> {
        &self.ctx.exec_writes
    }

    pub(crate) fn clock(&self) -> &crate::clock::CallClock {
        &self.clock
    }

    /// What the instance is handling now.
    pub fn handling(&self) -> Handling {
        self.handling
    }

    /// Set by the guest call entry points around each call.
    pub fn set_handling(&mut self, handling: Handling) {
        self.handling = handling;
    }

    /// Records that the instance owns `view`: it may `update`, `patch`,
    /// `close` and `refresh-after` it. At most [`MAX_OWNED_VIEWS`] are kept;
    /// past it the oldest view that is not a window is forgotten.
    pub fn own_view(&mut self, view: &str) {
        if self.owns_view(view) {
            return;
        }
        if self.views.len() == MAX_OWNED_VIEWS {
            // The oldest view that is not a window: a window stays owned
            // until it is closed (it holds one of the plugin's window slots).
            let at = self
                .views
                .iter()
                .position(|v| !self.windows.contains(v))
                .unwrap_or(0);
            if let Some(gone) = self.views.remove(at) {
                self.windows.retain(|w| *w != gone);
                self.web_views.remove(&gone);
                self.images.remove(&gone);
            }
        }
        self.views.push_back(view.to_owned());
    }

    /// The view is gone (closed, or its link left the screen for good).
    pub fn forget_view(&mut self, view: &str) {
        self.views.retain(|v| v != view);
        self.windows.retain(|v| v != view);
        self.web_views.remove(view);
        self.progress.remove(view);
        self.images.remove(view);
    }

    /// Whether `view` may hold an image under `key`: it has it already
    /// (replaced) or has room for one more.
    pub fn image_fits(&self, view: &str, key: &str) -> bool {
        self.images
            .get(view)
            .is_none_or(|keys| keys.contains(key) || keys.len() < MAX_VIEW_IMAGES)
    }

    /// Records that `view` holds an image under `key`.
    pub fn note_image(&mut self, view: &str, key: &str) {
        self.images
            .entry(view.to_owned())
            .or_default()
            .insert(key.to_owned());
    }

    /// Whether `view` is an owned view that shows a web page.
    pub fn is_web_view(&self, view: &str) -> bool {
        self.web_views.contains(view)
    }

    /// Records `view` as one the instance owns that shows a web page.
    pub fn own_web_view(&mut self, view: &str) {
        self.own_view(view);
        self.web_views.insert(view.to_owned());
    }

    /// How many windows the instance has open.
    pub fn windows_open(&self) -> usize {
        self.windows.len()
    }

    /// Records `view` as one of the instance's windows (and owns it).
    pub fn own_window(&mut self, view: &str) {
        self.own_view(view);
        if !self.windows.iter().any(|v| v == view) {
            self.windows.push(view.to_owned());
        }
    }

    /// Records whether `view` has a progress step set now.
    pub(crate) fn note_progress(&mut self, view: &str, set: bool) {
        if set {
            self.progress.insert(view.to_owned());
        } else {
            self.progress.remove(view);
        }
    }

    /// The views whose progress step is set, which are no longer tracked.
    pub(crate) fn take_progress(&mut self) -> std::collections::BTreeSet<String> {
        std::mem::take(&mut self.progress)
    }

    pub fn owns_view(&self, view: &str) -> bool {
        self.views.iter().any(|v| v == view)
    }

    /// The views the instance owns, oldest first.
    pub fn owned_views(&self) -> impl Iterator<Item = &str> {
        self.views.iter().map(String::as_str)
    }

    /// Appends one line to the instance log; `message` is already cut to
    /// 4 KB and `debug` calls never reach here.
    pub(crate) fn log_line(&self, level: &str, message: &str) {
        self.log.push(format!("[{level}] {message}\n").as_bytes());
    }

    /// The instance's stdout and stderr, at most [`LOG_CAPACITY`] bytes.
    pub fn log(&self) -> String {
        self.log.contents()
    }
}

impl WasiView for PluginState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl wasmtime_wasi_io::IoView for PluginState {
    fn table(&mut self) -> &mut ResourceTable {
        &mut self.table
    }
}

/// The linker every plugin instance uses: the allowed WASI interfaces and
/// every `parla:client-plugin` host interface of the `plugin` world.
pub fn linker(engine: &Engine) -> wasmtime::Result<Linker<PluginState>> {
    use wasmtime_wasi::cli::{WasiCli, WasiCliView};
    use wasmtime_wasi::clocks::{WasiClocks, WasiClocksView};
    use wasmtime_wasi::p2::bindings::{cli, clocks, random};
    use wasmtime_wasi::random::WasiRandom;

    type S = PluginState;
    let mut l = Linker::new(engine);
    wasmtime_wasi_io::add_to_linker_async(&mut l)?;
    clocks::wall_clock::add_to_linker::<S, WasiClocks>(&mut l, S::clocks)?;
    clocks::monotonic_clock::add_to_linker::<S, WasiClocks>(&mut l, S::clocks)?;
    random::random::add_to_linker::<S, WasiRandom>(&mut l, |t| t.wasi.random())?;
    random::insecure::add_to_linker::<S, WasiRandom>(&mut l, |t| t.wasi.random())?;
    random::insecure_seed::add_to_linker::<S, WasiRandom>(&mut l, |t| t.wasi.random())?;
    cli::environment::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::exit::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::stdin::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::stdout::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::stderr::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::terminal_input::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::terminal_output::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::terminal_stdin::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::terminal_stdout::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    cli::terminal_stderr::add_to_linker::<S, WasiCli>(&mut l, S::cli)?;
    crate::api::add_to_linker(&mut l)?;
    Ok(l)
}

/// Bounded stdout and stderr sink: keeps the last [`LOG_CAPACITY`] bytes and
/// never blocks or fails the guest.
#[derive(Clone, Default)]
struct LogPipe {
    buf: Arc<Mutex<VecDeque<u8>>>,
}

impl LogPipe {
    fn push(&self, bytes: &[u8]) {
        let mut buf = self.buf.lock().unwrap_or_else(PoisonError::into_inner);
        let bytes = &bytes[bytes.len().saturating_sub(LOG_CAPACITY)..];
        let overflow = (buf.len() + bytes.len()).saturating_sub(LOG_CAPACITY);
        buf.drain(..overflow);
        buf.extend(bytes);
    }

    fn contents(&self) -> String {
        let buf = self.buf.lock().unwrap_or_else(PoisonError::into_inner);
        let (a, b) = buf.as_slices();
        let mut v = Vec::with_capacity(buf.len());
        v.extend_from_slice(a);
        v.extend_from_slice(b);
        String::from_utf8_lossy(&v).into_owned()
    }
}

impl IsTerminal for LogPipe {
    fn is_terminal(&self) -> bool {
        false
    }
}

impl StdoutStream for LogPipe {
    fn p2_stream(&self) -> Box<dyn OutputStream> {
        Box::new(self.clone())
    }

    fn async_stream(&self) -> Box<dyn tokio::io::AsyncWrite + Send + Sync> {
        Box::new(self.clone())
    }
}

impl OutputStream for LogPipe {
    fn write(&mut self, bytes: Bytes) -> StreamResult<()> {
        self.push(&bytes);
        Ok(())
    }

    fn flush(&mut self) -> StreamResult<()> {
        Ok(())
    }

    fn check_write(&mut self) -> StreamResult<usize> {
        Ok(LOG_CAPACITY)
    }
}

#[wasmtime_wasi_io::async_trait]
impl wasmtime_wasi_io::poll::Pollable for LogPipe {
    async fn ready(&mut self) {}
}

impl tokio::io::AsyncWrite for LogPipe {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.push(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_table_is_capped() {
        let state = PluginState::new(MemoryLimiter::new(None));
        assert_eq!(state.table.max_capacity(), MAX_RESOURCES);
    }

    #[test]
    fn owned_views_are_bounded_and_unique() {
        let mut state = PluginState::new(MemoryLimiter::new(None));
        state.own_view("a");
        state.own_view("a");
        assert_eq!(state.owned_views().collect::<Vec<_>>(), ["a"]);
        for i in 0..MAX_OWNED_VIEWS {
            state.own_view(&format!("v{i}"));
        }
        assert_eq!(state.owned_views().count(), MAX_OWNED_VIEWS);
        assert!(!state.owns_view("a"), "the oldest view is forgotten");
        assert!(state.owns_view("v0"));
        state.forget_view("v0");
        assert!(!state.owns_view("v0"));
    }

    #[test]
    fn eviction_never_forgets_a_window() {
        let mut state = PluginState::new(MemoryLimiter::new(None));
        state.own_window("w");
        for i in 0..MAX_OWNED_VIEWS + 4 {
            state.own_view(&format!("v{i}"));
        }
        assert!(state.owns_view("w"), "the window is still owned");
        assert_eq!(state.windows_open(), 1);
        assert_eq!(state.owned_views().count(), MAX_OWNED_VIEWS);
        assert!(!state.owns_view("v0"), "the oldest other view went");
    }

    #[test]
    fn allow_list() {
        assert!(import_allowed("wasi:io/poll@0.2.12"));
        assert!(import_allowed("wasi:cli/terminal-stderr@0.2.0"));
        assert!(import_allowed("parla:client-plugin/host@0.2.0"));
        assert!(!import_allowed("wasi:filesystem/types@0.2.12"));
        assert!(!import_allowed("wasi:filesystem/preopens@0.2.12"));
        assert!(!import_allowed("wasi:sockets/tcp@0.2.12"));
        assert!(!import_allowed("wasi:http/outgoing-handler@0.2.12"));
        assert!(!import_allowed("wasi:io/poll@0.3.0"));
        assert!(!import_allowed("other:pkg/iface"));
    }

    #[test]
    fn log_keeps_the_newest_bytes() {
        let log = LogPipe::default();
        log.push(&vec![b'a'; LOG_CAPACITY]);
        log.push(b"tail");
        let s = log.contents();
        assert_eq!(s.len(), LOG_CAPACITY);
        assert!(s.ends_with("aaaatail"));
        log.push(&vec![b'b'; LOG_CAPACITY + 10]);
        assert_eq!(log.contents(), "b".repeat(LOG_CAPACITY));
    }
}
