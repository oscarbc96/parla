//! The clock and motion globals the media pipeline reads. They live here, the
//! lowest crate that needs them, and `components` re-exports them.

/// The clock UI code reads. Defaults to [`domain::SystemNow`]; visual tests
/// install a fixed one so relative times do not drift.
pub struct NowGlobal(pub std::sync::Arc<dyn domain::Now>);

impl gpui::Global for NowGlobal {}

/// Whether time-driven UI (GIF frames, timers) runs or holds still.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    #[default]
    Live,
    /// First frame only, nothing scheduled: for deterministic screenshots.
    Frozen,
}

impl gpui::Global for Motion {}

/// The current time from the installed clock.
pub fn now(cx: &gpui::App) -> jiff::Timestamp {
    match cx.try_global::<NowGlobal>() {
        Some(g) => g.0.now(),
        None => domain::Now::now(&domain::SystemNow),
    }
}

/// Seconds since the Unix epoch from the installed clock.
pub fn now_secs(cx: &gpui::App) -> i64 {
    now(cx).as_second()
}

/// The current motion mode.
pub fn motion(cx: &gpui::App) -> Motion {
    cx.try_global::<Motion>().copied().unwrap_or_default()
}

/// Sets the motion mode.
pub fn set_motion(cx: &mut gpui::App, m: Motion) {
    cx.set_global(m);
}

/// Installs a clock.
pub fn set_now(cx: &mut gpui::App, clock: std::sync::Arc<dyn domain::Now>) {
    cx.set_global(NowGlobal(clock));
}
