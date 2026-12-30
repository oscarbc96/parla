//! The Advanced page's "Right now" readout (the SettingsAdvanced board):
//! this machine's live memory, CPU and wakeups, as they are. Nothing is
//! compared with the perf budgets: those come from one reference machine and
//! build, so they mean nothing on a user's machine.
//!
//! It reads the process about once a second, and only while the Advanced
//! page is shown in a visible window: leaving the page, hiding the window or
//! closing Settings drops the timer, so it costs nothing off screen.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Global, Task, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics};

use super::{Page, SettingsView};
use crate::process_stats::{self, Sample};

/// How often the readout reads the process while it is shown.
pub const READOUT_INTERVAL: Duration = Duration::from_secs(1);

/// One value of the readout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    /// A rate that needs a second sample.
    Measuring,
    Value(f64),
    /// The OS does not report it.
    NotOnPlatform,
}

/// What the readout shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Readings {
    pub memory_mb: Reading,
    pub cpu_pct: Reading,
    pub wakeups_per_min: Reading,
}

impl Default for Readings {
    fn default() -> Self {
        Self {
            memory_mb: Reading::Measuring,
            cpu_pct: Reading::Measuring,
            wakeups_per_min: Reading::Measuring,
        }
    }
}

/// Whether this OS reports idle wakeups (Windows does not).
pub const WAKEUPS_SUPPORTED: bool = cfg!(not(windows));

/// The readings from sample `now`, with rates over the `elapsed` time since
/// `prev` (none yet: the rates are still measuring).
pub fn readings_between(
    prev: Option<&Sample>,
    now: &Sample,
    elapsed: Duration,
    wakeups_supported: bool,
) -> Readings {
    let secs = elapsed.as_secs_f64();
    let rate = |f: fn(&Sample) -> f64, scale: f64| match prev {
        Some(p) if secs > 0.0 => Reading::Value(((f(now) - f(p)) / secs * scale).max(0.0)),
        _ => Reading::Measuring,
    };
    Readings {
        memory_mb: Reading::Value(now.memory_mb),
        cpu_pct: rate(|s| s.cpu_s, 100.0),
        wakeups_per_min: if wakeups_supported {
            rate(|s| s.wakeups, 60.0)
        } else {
            Reading::NotOnPlatform
        },
    }
}

/// One drawn row: its label and the value text.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadoutRow {
    pub label: String,
    pub value: String,
    /// The value is a number (drawn in the mono face), not a status.
    pub numeric: bool,
}

/// The three rows of the readout: Memory, CPU and Wakeups, live values only.
pub fn readout_rows(r: &Readings, l: &i18n::Localizer) -> [ReadoutRow; 3] {
    let round = |v: f64, digits: i32| {
        let f = 10f64.powi(digits);
        (v * f).round() / f
    };
    let row = |label: String, reading: Reading, text: &dyn Fn(f64) -> String| {
        let (value, numeric) = match reading {
            Reading::Value(v) => (text(v), true),
            Reading::Measuring => (t!(l, "settings-readout-measuring").into_owned(), false),
            Reading::NotOnPlatform => (
                t!(l, "settings-readout-not-on-platform").into_owned(),
                false,
            ),
        };
        ReadoutRow {
            label,
            value,
            numeric,
        }
    };
    [
        row(
            t!(l, "settings-readout-memory").into_owned(),
            r.memory_mb,
            &|v| t!(l, "settings-readout-mb", value = round(v, 0)).into_owned(),
        ),
        row(
            t!(l, "settings-readout-cpu").into_owned(),
            r.cpu_pct,
            &|v| t!(l, "settings-readout-pct", value = round(v, 2)).into_owned(),
        ),
        row(
            t!(l, "settings-readout-wakeups").into_owned(),
            r.wakeups_per_min,
            &|v| t!(l, "settings-readout-per-min", value = round(v, 0)).into_owned(),
        ),
    ]
}

/// Where the readout reads the process counters; the tests install a fake.
#[derive(Clone)]
pub struct ReadoutSampler(Arc<dyn Fn() -> Option<Sample> + Send + Sync>);

impl ReadoutSampler {
    pub fn new(f: impl Fn() -> Option<Sample> + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }
}

impl Global for ReadoutSampler {}

/// Shows these readings instead of reading the process, and runs no timer
/// (the visual tests).
#[derive(Clone, Copy, Debug)]
pub struct PinnedReadout(pub Readings);

impl Global for PinnedReadout {}

/// The readout's state on the Settings view.
#[derive(Default)]
pub(super) struct LiveReadout {
    /// The once-a-second loop; dropping it stops the readout.
    task: Option<Task<()>>,
    last: Option<(Instant, Sample)>,
    readings: Readings,
    /// Follows the window being covered, minimised or shown again.
    visibility: Option<gpui::Subscription>,
}

impl SettingsView {
    /// Whether the readout's timer exists (the Advanced page is shown in a
    /// visible window).
    pub fn readout_running(&self) -> bool {
        self.readout.task.is_some()
    }

    /// What the readout shows now.
    pub fn readout_readings(&self) -> Readings {
        self.readout.readings
    }

    /// Starts the readout when the Advanced page is on screen and stops it
    /// otherwise; follows the window's visibility from the first call on.
    pub(super) fn sync_readout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.readout.visibility.is_none() {
            self.readout.visibility = Some(
                cx.observe_window_visibility(window, |v, visibility, _, cx| {
                    v.sync_readout_in(visibility.is_visible(), cx)
                }),
            );
        }
        self.sync_readout_in(window.is_visible(), cx);
    }

    fn sync_readout_in(&mut self, visible: bool, cx: &mut Context<Self>) {
        let shown = self.page == Page::Advanced
            && visible
            && !super::host(cx).idle_locked(cx)
            && cx.try_global::<PinnedReadout>().is_none();
        if !shown {
            self.stop_readout();
        } else if self.readout.task.is_none() {
            self.start_readout(cx);
        }
    }

    pub(super) fn stop_readout(&mut self) {
        self.readout.task = None;
        self.readout.last = None;
        self.readout.readings = Readings::default();
    }

    fn start_readout(&mut self, cx: &mut Context<Self>) {
        let sampler = cx
            .try_global::<ReadoutSampler>()
            .cloned()
            .unwrap_or_else(|| ReadoutSampler::new(process_stats::sample));
        self.readout.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let f = sampler.0.clone();
                let sample = cx.background_executor().spawn(async move { f() }).await;
                let now = cx.background_executor().now();
                let alive = this
                    .update(cx, |v, cx| {
                        if let Some(sample) = sample {
                            let prev = v.readout.last.as_ref();
                            v.readout.readings = readings_between(
                                prev.map(|(_, s)| s),
                                &sample,
                                prev.map_or(Duration::ZERO, |(at, _)| now - *at),
                                WAKEUPS_SUPPORTED,
                            );
                            v.readout.last = Some((now, sample));
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor().timer(READOUT_INTERVAL).await;
            }
        }));
    }

    /// The "Right now" section body: one row per live value, the label on
    /// the left and the value on the right.
    pub(super) fn readout_body(
        &self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        let readings = cx
            .try_global::<PinnedReadout>()
            .map_or(self.readout.readings, |p| p.0);
        let rows = readout_rows(&readings, l);
        let code = components::live_settings::code_font(cx);
        div()
            .id("settings-readout")
            .debug_selector(|| "settings-readout".into())
            .role(gpui::Role::Group)
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .max_w(metrics::LAYOUT_SETTINGS_CONTENT_MAX)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_5)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                let aria = [row.label.as_str(), row.value.as_str()].join(", ");
                let label = div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(colors.text_muted)
                    .child(row.label);
                let value = div()
                    .flex_none()
                    .whitespace_nowrap()
                    .when(row.numeric, |d| d.font_family(code.clone()))
                    .text_color(if row.numeric {
                        colors.text
                    } else {
                        colors.text_muted
                    })
                    .child(row.value);
                div()
                    .id(("settings-readout-row", i))
                    .text_size(metrics::font_size_xs())
                    .aria_label(aria)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(metrics::SPACE_5)
                    .h(metrics::text_rows(
                        metrics::layout_row_compact(),
                        &[metrics::font_size_xs()],
                    ))
                    .child(label)
                    .child(value)
            }))
    }
}
