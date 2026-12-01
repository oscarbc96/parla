//! The clock of one guest call: how long the call may still take, with the
//! time the host spends waiting for the user (a write confirmation) taken
//! out. The wall-clock timeout and the epoch deadline of a call both read
//! it, so a person reading a prompt is never what ends a call. Nothing is
//! polled: a paused call waits on a notification, and a pause is bounded by
//! whoever pauses (the confirmation's own timeout). A paused call runs no
//! guest code, so it also leaves the epoch ticker's count: with nothing else
//! in flight the ticker parks until the call resumes.

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::future::{Either, select};
use tokio::sync::Notify;

use crate::epoch::Pauser;

/// Shared by the engine's call entry points and the host calls of one
/// instance. Cheap to clone.
#[derive(Clone)]
pub(crate) struct CallClock(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    resumed: Notify,
}

struct State {
    started: Instant,
    budget: Duration,
    /// Finished pauses of the running call.
    paused: Duration,
    /// When the pause in progress began.
    since: Option<Instant>,
    depth: u32,
    /// Takes the running call out of the epoch ticker while it is paused.
    pauser: Option<Pauser>,
}

impl Default for CallClock {
    fn default() -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                started: Instant::now(),
                budget: Duration::ZERO,
                paused: Duration::ZERO,
                since: None,
                depth: 0,
                pauser: None,
            }),
            resumed: Notify::new(),
        }))
    }
}

impl CallClock {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the clock of a call that may take `budget`. `pauser` is the
    /// call's handle on the epoch ticker (`None`: the call is not ticked).
    pub(crate) fn begin(&self, budget: Duration, pauser: Option<Pauser>) {
        let mut state = self.lock();
        state.started = Instant::now();
        state.budget = budget;
        state.paused = Duration::ZERO;
        // A pause left over from a call that was dropped mid-wait ends when
        // its guard drops; its time is not this call's.
        state.since = state.since.map(|_| Instant::now());
        if state.since.is_some()
            && let Some(pauser) = &pauser
        {
            pauser.suspend();
        }
        state.pauser = pauser;
    }

    /// Stops the clock until the guard drops.
    pub(crate) fn pause(&self) -> Paused {
        let mut state = self.lock();
        state.depth += 1;
        if state.depth == 1 {
            state.since = Some(Instant::now());
            if let Some(pauser) = &state.pauser {
                pauser.suspend();
            }
        }
        Paused(self.clone())
    }

    /// What is left of the call's time; `None` while the clock is paused.
    pub(crate) fn remaining(&self) -> Option<Duration> {
        let state = self.lock();
        if state.since.is_some() {
            return None;
        }
        Some((state.budget + state.paused).saturating_sub(state.started.elapsed()))
    }

    /// Runs `call` until it finishes or its time is used up (`None`).
    /// `margin` is added once, so the epoch deadline normally fires first.
    pub(crate) async fn bound<F: Future>(&self, margin: Duration, call: F) -> Option<F::Output> {
        let mut call = pin!(call);
        loop {
            // Registered before the state is read, so a resume in between
            // is not missed.
            let mut resumed = pin!(self.0.resumed.notified());
            resumed.as_mut().enable();
            let waited = match self.remaining() {
                None => match select(call.as_mut(), resumed).await {
                    Either::Left((out, _)) => return Some(out),
                    Either::Right(_) => continue,
                },
                Some(left) => {
                    let timer = pin!(tokio::time::sleep(left + margin));
                    match select(call.as_mut(), timer).await {
                        Either::Left((out, _)) => return Some(out),
                        Either::Right(_) => self.remaining(),
                    }
                }
            };
            // The timer fired: over, unless a pause began or ended meanwhile.
            if waited.is_some_and(|left| left.is_zero()) {
                return None;
            }
        }
    }
}

/// The clock is stopped while this lives.
#[must_use = "the clock runs again when the guard drops"]
pub(crate) struct Paused(CallClock);

impl Drop for Paused {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.depth = state.depth.saturating_sub(1);
        if state.depth == 0 {
            if let Some(since) = state.since.take() {
                state.paused += since.elapsed();
            }
            // Before the waiters wake: the guest may run again at once.
            if let Some(pauser) = &state.pauser {
                pauser.resume();
            }
            drop(state);
            self.0.0.resumed.notify_waiters();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_call_within_its_time_finishes_and_a_long_one_does_not() {
        rt().block_on(async {
            let clock = CallClock::default();
            clock.begin(200 * MS, None);
            assert_eq!(clock.bound(MS, async { 7 }).await, Some(7));
            clock.begin(20 * MS, None);
            let slow = tokio::time::sleep(500 * MS);
            assert_eq!(clock.bound(MS, slow).await, None);
        });
    }

    #[test]
    fn paused_time_does_not_count() {
        rt().block_on(async {
            let clock = CallClock::default();
            clock.begin(60 * MS, None);
            let inner = clock.clone();
            // Far longer than the budget, all of it paused.
            let out = clock
                .bound(MS, async move {
                    let paused = inner.pause();
                    assert_eq!(inner.remaining(), None);
                    tokio::time::sleep(300 * MS).await;
                    drop(paused);
                    inner.remaining()
                })
                .await;
            let left = out.expect("the pause does not end the call");
            assert!(left.is_some_and(|left| left > 20 * MS), "{left:?}");
        });
    }

    #[test]
    fn time_after_a_pause_counts_again() {
        rt().block_on(async {
            let clock = CallClock::default();
            clock.begin(40 * MS, None);
            let inner = clock.clone();
            let started = Instant::now();
            let out = clock
                .bound(MS, async move {
                    let paused = inner.pause();
                    tokio::time::sleep(150 * MS).await;
                    drop(paused);
                    tokio::time::sleep(2_000 * MS).await;
                })
                .await;
            assert_eq!(out, None);
            let took = started.elapsed();
            assert!(took >= 150 * MS && took < 1_000 * MS, "{took:?}");
        });
    }

    #[test]
    fn a_paused_call_leaves_the_ticker_and_returns_to_it() {
        let ticker = crate::epoch::EpochTicker::new(wasmtime::Engine::default());
        let clock = CallClock::default();
        let call = ticker.enter();
        clock.begin(60 * MS, Some(call.pauser()));
        assert!(ticker.is_running());
        let outer = clock.pause();
        let inner = clock.pause();
        assert!(!ticker.is_running());
        assert_eq!(ticker.in_flight(), 1);
        drop(outer);
        assert!(!ticker.is_running(), "one pause is still open");
        drop(inner);
        assert!(ticker.is_running());
        drop(call);
        assert!(!ticker.is_running());
    }

    /// A call dropped mid-wait leaves its pause open: the next call on the
    /// same instance starts paused, off the ticker, until that pause ends.
    #[test]
    fn a_call_begun_during_a_leftover_pause_starts_off_the_ticker() {
        let ticker = crate::epoch::EpochTicker::new(wasmtime::Engine::default());
        let clock = CallClock::default();
        let first = ticker.enter();
        clock.begin(60 * MS, Some(first.pauser()));
        let leftover = clock.pause();
        drop(first);

        let second = ticker.enter();
        clock.begin(60 * MS, Some(second.pauser()));
        assert_eq!(clock.remaining(), None);
        assert!(!ticker.is_running());
        drop(leftover);
        assert!(ticker.is_running());
        drop(second);
        assert!(!ticker.is_running());
    }
}
