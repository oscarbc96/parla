//! Epoch ticker: one thread for the engine's lifetime that bumps the engine's
//! epoch every [`TICK`] while at least one guest call runs. With nothing to
//! time (no call in flight, or every call waiting for the user) the thread is
//! parked on a condition variable with no timeout, so an idle app has no
//! plugin timer at all. Nothing on the caller's side ever joins it.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use wasmtime::Engine;

/// Epoch tick. Deadlines are whole ticks, so a 50 ms deadline fires at about
/// 50 to 60 ms (M8 A1 spike: 52 ms median).
pub const TICK: Duration = Duration::from_millis(10);

/// Counts the guest calls in flight and wakes the ticker thread when the
/// first one starts to run. The thread is spawned by the first call and ends
/// when the last handle and guard are gone. Cheap to clone.
#[derive(Clone)]
pub struct EpochTicker {
    owner: Arc<Owner>,
}

/// Held by the handles and the call guards, never by the thread: dropping
/// the last one tells the thread to exit.
struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.lock().shutdown = true;
        self.0.wake.notify_one();
    }
}

struct Shared {
    engine: Engine,
    state: Mutex<State>,
    wake: Condvar,
    spawns: AtomicU64,
    wakeups: AtomicU64,
    ticks: AtomicU64,
    alive: AtomicBool,
}

#[derive(Default)]
struct State {
    /// Calls between `enter` and the drop of their guard.
    in_flight: usize,
    /// Those of them that are not suspended: the ticker ticks while > 0.
    ticking: usize,
    spawned: bool,
    /// The thread waits with no timeout.
    parked: bool,
    shutdown: bool,
}

/// What one call is doing; changed only under the state lock.
const RUNNING: u8 = 0;
const SUSPENDED: u8 = 1;
const DONE: u8 = 2;

/// Counters of the ticker thread, for tests.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickerStats {
    /// Threads ever spawned: at most one.
    pub spawns: u64,
    /// Returns from the timed wait between ticks.
    pub wakeups: u64,
    /// Epoch increments.
    pub ticks: u64,
}

/// Watches the ticker thread without keeping it alive, for tests.
#[doc(hidden)]
pub struct TickerProbe(Arc<Shared>);

impl TickerProbe {
    /// True from the spawn of the thread until it returns.
    pub fn thread_alive(&self) -> bool {
        self.0.alive.load(Ordering::Acquire)
    }
}

impl EpochTicker {
    pub fn new(engine: Engine) -> Self {
        EpochTicker {
            owner: Arc::new(Owner(Arc::new(Shared {
                engine,
                state: Mutex::new(State::default()),
                wake: Condvar::new(),
                spawns: AtomicU64::new(0),
                wakeups: AtomicU64::new(0),
                ticks: AtomicU64::new(0),
                alive: AtomicBool::new(false),
            }))),
        }
    }

    fn shared(&self) -> &Arc<Shared> {
        &self.owner.0
    }

    /// Marks a guest call in flight until the guard drops.
    pub fn enter(&self) -> InFlight {
        let shared = self.shared();
        let mut state = shared.lock();
        state.in_flight += 1;
        state.ticking += 1;
        if !state.spawned {
            state.spawned = true;
            spawn(shared.clone());
        } else if state.parked {
            shared.wake.notify_one();
        }
        InFlight {
            owner: self.owner.clone(),
            slot: Arc::new(AtomicU8::new(RUNNING)),
        }
    }

    /// Guest calls in flight now, suspended ones included.
    pub fn in_flight(&self) -> usize {
        self.shared().lock().in_flight
    }

    /// True while the ticker ticks: a call is in flight and not suspended.
    pub fn is_running(&self) -> bool {
        self.shared().lock().ticking > 0
    }

    /// True while the thread waits with no timeout (or does not exist yet).
    #[doc(hidden)]
    pub fn is_parked(&self) -> bool {
        let state = self.shared().lock();
        !state.spawned || state.parked
    }

    #[doc(hidden)]
    pub fn stats(&self) -> TickerStats {
        let shared = self.shared();
        TickerStats {
            spawns: shared.spawns.load(Ordering::Relaxed),
            wakeups: shared.wakeups.load(Ordering::Relaxed),
            ticks: shared.ticks.load(Ordering::Relaxed),
        }
    }

    #[doc(hidden)]
    pub fn probe(&self) -> TickerProbe {
        TickerProbe(self.shared().clone())
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// RAII guard for one guest call. Dropping it never blocks on the thread.
#[must_use = "the call counts as in flight only while the guard lives"]
pub struct InFlight {
    owner: Arc<Owner>,
    slot: Arc<AtomicU8>,
}

impl InFlight {
    /// The handle that takes this call out of the ticking count while it
    /// waits for the user.
    pub(crate) fn pauser(&self) -> Pauser {
        Pauser {
            shared: self.owner.0.clone(),
            slot: self.slot.clone(),
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut state = self.owner.0.lock();
        state.in_flight -= 1;
        if self.slot.swap(DONE, Ordering::Relaxed) == RUNNING {
            state.ticking -= 1;
        }
        // No notify: the thread sees the count at its next tick and parks.
    }
}

/// Suspends and resumes the ticking of one call. It acts on that call only:
/// after the call's guard dropped both are no-ops, so a pause that outlives
/// its call cannot stop or start the ticking of another one.
#[derive(Clone)]
pub(crate) struct Pauser {
    shared: Arc<Shared>,
    slot: Arc<AtomicU8>,
}

impl Pauser {
    /// The call runs no guest code for a while: it needs no ticks.
    pub(crate) fn suspend(&self) {
        let mut state = self.shared.lock();
        if self.slot.load(Ordering::Relaxed) == RUNNING {
            self.slot.store(SUSPENDED, Ordering::Relaxed);
            state.ticking -= 1;
        }
    }

    /// The call may run guest code again.
    pub(crate) fn resume(&self) {
        let mut state = self.shared.lock();
        if self.slot.load(Ordering::Relaxed) == SUSPENDED {
            self.slot.store(RUNNING, Ordering::Relaxed);
            state.ticking += 1;
            if state.parked {
                self.shared.wake.notify_one();
            }
        }
    }
}

fn spawn(shared: Arc<Shared>) {
    shared.spawns.fetch_add(1, Ordering::Relaxed);
    shared.alive.store(true, Ordering::Release);
    // Detached: it exits by itself when the last `Owner` drops.
    std::thread::Builder::new()
        .name("parla-client-plugin-epoch".into())
        .spawn(move || {
            run(&shared);
            shared.alive.store(false, Ordering::Release);
        })
        .expect("spawn the plugin epoch ticker");
}

fn run(shared: &Shared) {
    let mut state = shared.lock();
    loop {
        // Nothing to time: wait for a call, with no timeout.
        while state.ticking == 0 && !state.shutdown {
            state.parked = true;
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.parked = false;
        if state.shutdown {
            return;
        }
        // An absolute schedule: oversleeping one tick does not delay the
        // next (a drifting ticker missed 50 ms deadlines by up to 100 ms
        // under load in the A1 spike).
        let mut next = Instant::now() + TICK;
        while state.ticking > 0 && !state.shutdown {
            let wait = next.saturating_duration_since(Instant::now());
            state = shared
                .wake
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            shared.wakeups.fetch_add(1, Ordering::Relaxed);
            if state.ticking > 0 && Instant::now() >= next {
                shared.engine.increment_epoch();
                shared.ticks.fetch_add(1, Ordering::Relaxed);
                next += TICK;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    fn until(what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + LIMIT;
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_suspended_call_does_not_tick_and_ticks_again_when_resumed() {
        let ticker = EpochTicker::new(Engine::default());
        let call = ticker.enter();
        let pauser = call.pauser();
        assert!(ticker.is_running());

        pauser.suspend();
        pauser.suspend();
        assert_eq!(ticker.in_flight(), 1);
        assert!(!ticker.is_running());
        until("the ticker never parked", || ticker.is_parked());
        let paused = ticker.stats();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(ticker.stats(), paused, "ticked while suspended");

        // Resumed: the epoch moves again, so a busy guest meets its deadline.
        pauser.resume();
        pauser.resume();
        assert!(ticker.is_running());
        until("no tick after the resume", || {
            ticker.stats().ticks >= paused.ticks + 3
        });
        drop(call);
        assert!(!ticker.is_running());
        assert_eq!(ticker.in_flight(), 0);
        assert_eq!(ticker.stats().spawns, 1);
    }

    #[test]
    fn a_pause_that_outlives_its_call_leaves_other_calls_alone() {
        let ticker = EpochTicker::new(Engine::default());
        let ended = ticker.enter();
        let stale = ended.pauser();
        stale.suspend();
        drop(ended);
        assert_eq!(ticker.in_flight(), 0);

        let other = ticker.enter();
        stale.suspend();
        assert!(ticker.is_running(), "a stale pause stopped another call");
        stale.resume();
        drop(other);
        assert!(!ticker.is_running(), "a stale resume left the ticker on");
        assert_eq!(ticker.in_flight(), 0);
    }

    #[test]
    fn a_call_that_ends_suspended_is_counted_once() {
        let ticker = EpochTicker::new(Engine::default());
        let other = ticker.enter();
        let call = ticker.enter();
        call.pauser().suspend();
        drop(call);
        assert!(ticker.is_running());
        assert_eq!(ticker.in_flight(), 1);
        drop(other);
        assert!(!ticker.is_running());
    }

    #[test]
    fn the_thread_exits_when_the_last_handle_drops() {
        let ticker = EpochTicker::new(Engine::default());
        let probe = ticker.probe();
        assert!(!probe.thread_alive(), "no thread before the first call");
        let call = ticker.enter();
        assert!(probe.thread_alive());
        // A guard keeps the thread: its call still needs the epoch.
        drop(ticker);
        assert!(probe.thread_alive());
        drop(call);
        until("the ticker outlived its handles", || !probe.thread_alive());
    }
}
