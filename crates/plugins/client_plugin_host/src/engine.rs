//! The plugin engine.
//!
//! - Lazy: no wasmtime engine, linker or thread exists until the first
//!   plugin is loaded. On macOS the engine then keeps one blocked Mach
//!   exception-port thread for the life of the process (M8 A1 spike).
//! - Config: component model, cranelift targeting Pulley (interpreter, no
//!   executable memory), epoch interruption, copy-on-write
//!   memory images, no fuel, serial compilation (no `parallel-compilation`).
//! - Every store has a [`MemoryLimiter`] and an epoch deadline that traps; a
//!   trap ends that instance only, never the app.
//! - The [`EpochTicker`] thread runs only while a guest call is in flight.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use sha2::{Digest, Sha256};
use wasmtime::component::{
    Component, ComponentNamedList, Func, Instance, Lift, Linker, Lower, Val,
};
use wasmtime::{Config, Engine, Store, Strategy};

use crate::cache::{CacheError, PrecompileCache};
use crate::context::PluginContext;
use crate::epoch::{EpochTicker, InFlight, TICK};
use crate::lifecycle::FailureReason;
use crate::limits::MemoryLimiter;
use crate::linker::{self, PluginState};

/// The pinned wasmtime version (checked against `Cargo.toml` by a test).
pub const WASMTIME_VERSION: &str = "48.0.11";

/// Describes [`config`]; part of [`engine_tag`], so change it with the config.
const CONFIG_FINGERPRINT: &str = "component-model;cranelift;pulley;epoch-interruption;memory-init-cow;no-fuel;serial-compilation";

/// Deadline of instantiation (start functions), the same as `activate`.
pub const INSTANTIATE_DEADLINE: Duration = Duration::from_secs(1);

/// Epoch deadline while no call runs. Other instances' calls still move the
/// epoch, but never this far; it only keeps a stale deadline from firing.
const IDLE_DEADLINE: u64 = u64::MAX / 2;

/// The Pulley target for the host pointer width.
#[cfg(target_pointer_width = "64")]
const PULLEY_TARGET: &str = "pulley64";
#[cfg(target_pointer_width = "32")]
const PULLEY_TARGET: &str = "pulley32";

/// The engine config shared by the app and the precompile child.
pub fn config() -> Config {
    let mut c = Config::new();
    c.wasm_component_model(true);
    c.strategy(Strategy::Cranelift);
    // Run plugins on the Pulley interpreter: Cranelift compiles to Pulley
    // bytecode, so no native code is generated and no memory is ever made
    // executable (macOS hardened runtime needs no JIT entitlement).
    c.target(PULLEY_TARGET).expect("pulley target is built in");
    c.epoch_interruption(true);
    c.memory_init_cow(true);
    c.consume_fuel(false);
    c
}

/// Names the engine a `.cwasm` was compiled for: a hash of the wasmtime
/// version, [`config`] and the target. 16 hex digits.
pub fn engine_tag() -> String {
    let digest = Sha256::digest(format!(
        "wasmtime={WASMTIME_VERSION};config={CONFIG_FINGERPRINT};target={}-{}",
        std::env::consts::ARCH,
        std::env::consts::OS
    ));
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Cache(#[from] CacheError),
    #[error("plugin engine: {0}")]
    Wasmtime(String),
    #[error("plugin imports {0}, which Parla does not provide")]
    ForbiddenImport(String),
}

impl EngineError {
    fn from_cache(e: CacheError) -> Self {
        match e {
            CacheError::ForbiddenImport(name) => EngineError::ForbiddenImport(name),
            other => EngineError::Cache(other),
        }
    }
}

/// Why a guest call failed.
#[derive(Debug, thiserror::Error)]
pub enum CallError {
    #[error("the plugin ran past its deadline")]
    Deadline,
    #[error("the plugin ran out of memory")]
    MemoryLimit,
    #[error("the plugin crashed: {0}")]
    Trap(String),
    #[error("the plugin exited with status {0}")]
    Exit(i32),
    #[error("plugin call failed: {0}")]
    Host(String),
}

impl CallError {
    /// Why the plugin's store ended, for the stopped card; `None` for a host
    /// error, which is not the plugin's doing.
    pub fn failure_reason(&self) -> Option<FailureReason> {
        match self {
            CallError::MemoryLimit => Some(FailureReason::MemoryLimit),
            CallError::Deadline => Some(FailureReason::Deadline),
            CallError::Trap(_) | CallError::Exit(_) => Some(FailureReason::Crashed),
            CallError::Host(_) => None,
        }
    }

    /// A trap leaves the instance unusable; its store must be dropped.
    pub fn is_trap(&self) -> bool {
        matches!(
            self,
            CallError::Deadline | CallError::MemoryLimit | CallError::Trap(_)
        )
    }
}

struct Parts {
    engine: Engine,
    linker: Linker<PluginState>,
    ticker: EpochTicker,
}

/// Owns the lazily created wasmtime engine, the linker and the epoch ticker.
pub struct PluginEngine {
    parts: OnceLock<Result<Parts, String>>,
    deadline_scale: u32,
}

impl Default for PluginEngine {
    fn default() -> Self {
        Self {
            parts: OnceLock::new(),
            deadline_scale: 1,
        }
    }
}

impl PluginEngine {
    /// Creates nothing: the engine comes with the first [`load`](Self::load).
    pub fn new() -> Self {
        Self::default()
    }

    /// Multiplies every deadline (instantiation and calls). Tests on a loaded
    /// machine use it; the app keeps 1.
    pub fn with_deadline_scale(mut self, scale: u32) -> Self {
        self.deadline_scale = scale.max(1);
        self
    }

    fn scaled(&self, deadline: Duration) -> Duration {
        deadline.saturating_mul(self.deadline_scale)
    }

    /// True once the wasmtime engine exists.
    pub fn is_created(&self) -> bool {
        self.parts.get().is_some()
    }

    fn parts(&self) -> Result<&Parts, EngineError> {
        self.parts
            .get_or_init(|| {
                let engine = Engine::new(&config()).map_err(|e| format!("{e:#}"))?;
                let linker = linker::linker(&engine).map_err(|e| format!("{e:#}"))?;
                let ticker = EpochTicker::new(engine.clone());
                Ok(Parts {
                    engine,
                    linker,
                    ticker,
                })
            })
            .as_ref()
            .map_err(|e| EngineError::Wasmtime(e.clone()))
    }

    /// The wasmtime engine, created on first use.
    pub fn engine(&self) -> Result<&Engine, EngineError> {
        Ok(&self.parts()?.engine)
    }

    /// Loads a plugin version from the precompile cache (compiling it in the
    /// child process if needed) and checks its imports. Blocking: file reads
    /// and possibly a compile.
    pub fn load(
        &self,
        cache: &PrecompileCache,
        id: &str,
        version: &str,
        wasm: &Path,
    ) -> Result<Component, EngineError> {
        let bytes = cache
            .load(id, version, wasm)
            .map_err(EngineError::from_cache)?;
        let engine = self.engine()?;
        let component = match deserialize(engine, &bytes) {
            Ok(c) => c,
            Err(_) => {
                // Built by another engine despite its hash: compile once
                // more and give up if that fails too.
                drop(bytes);
                cache.invalidate(id, version)?;
                let bytes = cache
                    .load(id, version, wasm)
                    .map_err(EngineError::from_cache)?;
                deserialize(engine, &bytes)?
            }
        };
        if let Some(name) = linker::forbidden_import(engine, &component) {
            return Err(EngineError::ForbiddenImport(name));
        }
        Ok(component)
    }

    /// A new instance in its own store, capped at `memory_mb` (manifest
    /// value; `None` is the default 16 MiB), with an empty grant and a
    /// backend that refuses every call. The app uses
    /// [`instantiate_with`](Self::instantiate_with) instead.
    pub async fn instantiate(
        &self,
        component: &Component,
        memory_mb: Option<u32>,
    ) -> Result<PluginInstance, EngineError> {
        self.instantiate_with(component, PluginContext::with_memory(memory_mb))
            .await
    }

    /// A new instance in its own store for `context`: its grant, manifest,
    /// backend and memory cap.
    pub async fn instantiate_with(
        &self,
        component: &Component,
        context: PluginContext,
    ) -> Result<PluginInstance, EngineError> {
        let parts = self.parts()?;
        let mut store = Store::new(&parts.engine, PluginState::with_context(context));
        store.limiter(|s| &mut s.limiter);
        // The epoch deadline of a call is reached: the call is over unless
        // its clock was paused meanwhile (the host waited for the user),
        // and then it gets what its clock has left. A paused call is off the
        // ticker, so the epoch may not have moved during the pause; either
        // way the new deadline is counted from the clock, not from the epoch.
        store.epoch_deadline_callback(|store| match store.data().clock().remaining() {
            Some(left) if left.is_zero() => Err(wasmtime::Trap::Interrupt.into()),
            Some(left) => Ok(wasmtime::UpdateDeadline::Continue(ticks(left))),
            None => Ok(wasmtime::UpdateDeadline::Continue(1)),
        });
        // Start functions run during instantiation: bound them too.
        let instantiate_deadline = self.scaled(INSTANTIATE_DEADLINE);
        let guard = parts.ticker.enter();
        store
            .data()
            .clock()
            .begin(instantiate_deadline, Some(guard.pauser()));
        store.set_epoch_deadline(ticks(instantiate_deadline));
        // Bounded in wall time too: a start function that sleeps in a host
        // call is not running guest code, so the epoch alone cannot stop it.
        let instance = match tokio::time::timeout(
            wall_deadline(instantiate_deadline),
            parts.linker.instantiate_async(&mut store, component),
        )
        .await
        {
            Ok(r) => r.map_err(|e| EngineError::Wasmtime(format!("{e:#}"))),
            Err(_) => Err(EngineError::Wasmtime(
                "instantiation ran past its deadline".into(),
            )),
        };
        store.set_epoch_deadline(IDLE_DEADLINE);
        drop(guard);
        Ok(PluginInstance {
            store,
            instance: instance?,
            trapped: false,
            failure: None,
        })
    }

    /// Marks a guest call in flight (the ticker ticks until the guard drops).
    pub fn begin_call(&self) -> Result<InFlight, EngineError> {
        Ok(self.parts()?.ticker.enter())
    }

    /// Calls `func` with a deadline: the epoch deadline stops a guest that
    /// runs, and a wall-clock timeout one tick later stops a guest that waits
    /// in a host call (a sleep through `wasi:io/poll`). Neither counts the
    /// time a host call waits for the user to confirm a write: that wait
    /// pauses the call's clock and has its own timeout. Any failure (a trap,
    /// the deadline, `exit`, a host error) marks the instance unusable; later
    /// calls fail without entering the guest. Needs a Tokio runtime with time
    /// enabled.
    pub async fn call(
        &self,
        plugin: &mut PluginInstance,
        func: Func,
        params: &[Val],
        results: &mut [Val],
        deadline: Duration,
    ) -> Result<(), CallError> {
        let deadline = self.scaled(deadline);
        if plugin.trapped {
            return Err(CallError::Trap("the instance trapped earlier".into()));
        }
        let guard = self
            .begin_call()
            .map_err(|e| CallError::Host(e.to_string()))?;
        let clock = plugin.store.data().clock().clone();
        clock.begin(deadline, Some(guard.pauser()));
        plugin.store.set_epoch_deadline(ticks(deadline));
        // Pessimistic until the call returns: if this future is dropped
        // mid-call (the caller gave up) the store is left inside the guest
        // and must not be entered again.
        plugin.trapped = true;
        let result = clock
            .bound(TICK, func.call_async(&mut plugin.store, params, results))
            .await;
        plugin.store.set_epoch_deadline(IDLE_DEADLINE);
        drop(guard);
        let result = match result {
            Some(r) => r.map_err(|e| classify(plugin.store.data().limiter(), &e)),
            // The call future was dropped mid-call: the store is unusable.
            None => Err(CallError::Deadline),
        };
        plugin.trapped = result.is_err();
        if let Err(e) = &result {
            plugin.failure = plugin.failure.or(e.failure_reason());
        }
        // Whatever step the call left set is cleared in the app.
        plugin.store.data_mut().clear_progress().await;
        result
    }

    /// [`call`](Self::call) with statically typed parameters and results:
    /// the same deadline and the same rule that any failure inside the guest
    /// marks the instance unusable. A `func` whose signature is not
    /// `P -> R` fails with [`CallError::Host`] before the guest runs and
    /// leaves the instance usable.
    pub async fn call_typed<P, R>(
        &self,
        plugin: &mut PluginInstance,
        func: Func,
        params: P,
        deadline: Duration,
    ) -> Result<R, CallError>
    where
        P: ComponentNamedList + Lower + Send + Sync,
        R: ComponentNamedList + Lift + Send + Sync + 'static,
    {
        let deadline = self.scaled(deadline);
        if plugin.trapped {
            return Err(CallError::Trap("the instance trapped earlier".into()));
        }
        let typed = func
            .typed::<P, R>(&plugin.store)
            .map_err(|e| CallError::Host(format!("{e:#}")))?;
        let guard = self
            .begin_call()
            .map_err(|e| CallError::Host(e.to_string()))?;
        let clock = plugin.store.data().clock().clone();
        clock.begin(deadline, Some(guard.pauser()));
        plugin.store.set_epoch_deadline(ticks(deadline));
        // Pessimistic until the call returns: if this future is dropped
        // mid-call (the caller gave up) the store is left inside the guest
        // and must not be entered again.
        plugin.trapped = true;
        let result = clock
            .bound(TICK, typed.call_async(&mut plugin.store, params))
            .await;
        plugin.store.set_epoch_deadline(IDLE_DEADLINE);
        drop(guard);
        let result = match result {
            Some(r) => r.map_err(|e| classify(plugin.store.data().limiter(), &e)),
            // The call future was dropped mid-call: the store is unusable.
            None => Err(CallError::Deadline),
        };
        plugin.trapped = result.is_err();
        if let Err(e) = &result {
            plugin.failure = plugin.failure.or(e.failure_reason());
        }
        // Whatever step the call left set is cleared in the app.
        plugin.store.data_mut().clear_progress().await;
        result
    }

    /// Guest calls in flight now.
    pub fn calls_in_flight(&self) -> usize {
        match self.parts.get() {
            Some(Ok(p)) => p.ticker.in_flight(),
            _ => 0,
        }
    }

    /// Ticker counters, for tests.
    #[doc(hidden)]
    pub fn ticker_stats(&self) -> crate::epoch::TickerStats {
        match self.parts.get() {
            Some(Ok(p)) => p.ticker.stats(),
            _ => Default::default(),
        }
    }

    /// True while the ticker thread waits with no timeout, for tests.
    #[doc(hidden)]
    pub fn ticker_parked(&self) -> bool {
        matches!(self.parts.get(), Some(Ok(p)) if p.ticker.is_parked())
    }

    /// Watches the ticker thread without keeping it alive, for tests.
    #[doc(hidden)]
    pub fn ticker_probe(&self) -> Option<crate::epoch::TickerProbe> {
        match self.parts.get() {
            Some(Ok(p)) => Some(p.ticker.probe()),
            _ => None,
        }
    }

    /// True while the epoch ticker ticks: a call is in flight and is not
    /// waiting for the user.
    pub fn ticker_running(&self) -> bool {
        matches!(self.parts.get(), Some(Ok(p)) if p.ticker.is_running())
    }
}

/// One plugin instance and its store.
pub struct PluginInstance {
    store: Store<PluginState>,
    instance: Instance,
    trapped: bool,
    /// Why the first failed call ended the store, when it was the plugin's
    /// doing.
    failure: Option<FailureReason>,
}

impl PluginInstance {
    /// The function `name` of the exported interface `interface`
    /// (`parla:client-plugin/lifecycle@0.2.0`, `activate`).
    pub fn export_func(&mut self, interface: &str, name: &str) -> Option<Func> {
        let iface = self
            .instance
            .get_export_index(&mut self.store, None, interface)?;
        let func = self
            .instance
            .get_export_index(&mut self.store, Some(&iface), name)?;
        self.instance.get_func(&mut self.store, func)
    }

    /// The instance's grant.
    pub fn grant(&self) -> &std::sync::Arc<crate::caps::Grant> {
        self.store.data().grant()
    }

    /// The instance's manifest.
    pub fn manifest(&self) -> &std::sync::Arc<crate::manifest::Manifest> {
        self.store.data().manifest()
    }

    /// Records that the instance owns `view` (the app hands a view id to
    /// the plugin outside [`renderer::render`](crate::renderer::render),
    /// for example a slash note).
    pub fn own_view(&mut self, view: &str) {
        self.store.data_mut().own_view(view);
    }

    /// The view is gone: the instance may no longer update it.
    pub fn forget_view(&mut self, view: &str) {
        self.store.data_mut().forget_view(view);
    }

    pub fn owns_view(&self, view: &str) -> bool {
        self.store.data().owns_view(view)
    }

    /// True after a trap: drop this instance and make a new one.
    pub fn trapped(&self) -> bool {
        self.trapped
    }

    /// Why the store ended (memory cap, deadline, crash), once a call failed.
    pub fn failure(&self) -> Option<FailureReason> {
        self.failure
    }

    /// The store's memory cap in MiB, as the stopped card names it.
    pub fn memory_mb(&self) -> u32 {
        u32::try_from(self.store.data().cap_bytes() >> 20).unwrap_or(u32::MAX)
    }

    /// The instance's stdout and stderr (bounded).
    pub fn log(&self) -> String {
        self.store.data().log()
    }

    pub fn store(&self) -> &Store<PluginState> {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store<PluginState> {
        &mut self.store
    }

    pub fn instance(&self) -> Instance {
        self.instance
    }
}

fn deserialize(engine: &Engine, bytes: &[u8]) -> Result<Component, EngineError> {
    // SAFETY: `bytes` is the buffer `PrecompileCache::load` read once and
    // checked against the SHA-256 recorded when this app's precompile child
    // wrote it; no later change to the file reaches it. wasmtime also checks
    // the engine compatibility header.
    unsafe { Component::deserialize(engine, bytes) }
        .map_err(|e| EngineError::Wasmtime(format!("{e:#}")))
}

/// Whole ticks covering `d`, at least one.
fn ticks(d: Duration) -> u64 {
    let tick = TICK.as_nanos();
    (d.as_nanos().div_ceil(tick)).max(1) as u64
}

/// The wall-clock bound of a call: the deadline plus one tick, so a running
/// guest is normally stopped by the epoch first.
fn wall_deadline(d: Duration) -> Duration {
    d + TICK
}

fn classify(limiter: &MemoryLimiter, e: &wasmtime::Error) -> CallError {
    if let Some(exit) = e.downcast_ref::<wasmtime_wasi::I32Exit>() {
        return CallError::Exit(exit.0);
    }
    match e.downcast_ref::<wasmtime::Trap>() {
        Some(wasmtime::Trap::Interrupt) => CallError::Deadline,
        Some(_) if limiter.refused() => CallError::MemoryLimit,
        Some(trap) => CallError::Trap(trap.to_string()),
        None => CallError::Host(format!("{e:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasmtime_version_matches_the_pin() {
        let manifest = include_str!("../Cargo.toml");
        let pin = format!("wasmtime = {{ version = \"={WASMTIME_VERSION}\"");
        assert!(
            manifest.contains(&pin),
            "update WASMTIME_VERSION with the pin"
        );
    }

    #[test]
    fn deadlines_round_up_to_ticks() {
        assert_eq!(ticks(Duration::from_millis(50)), 5);
        assert_eq!(ticks(Duration::from_millis(51)), 6);
        assert_eq!(ticks(Duration::ZERO), 1);
    }

    #[test]
    fn engine_tag_is_16_hex() {
        let tag = engine_tag();
        assert_eq!(tag.len(), 16);
        assert!(tag.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
