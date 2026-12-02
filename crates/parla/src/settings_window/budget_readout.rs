//! The Advanced page's "Right now" readout (the SettingsAdvanced board):
//! memory, idle CPU, wakeups at idle and the scroll frame budget, each
//! against its limit in the perf budget file.
//!
//! It reads the process about once a second, and only while the Advanced
//! page is shown in a visible window: leaving the page, hiding the window or
//! closing Settings drops the timer, so it costs nothing off screen. The app
//! does not time its frames outside the perf harness, so the scroll frame row
//! shows the budget only.

use std::sync::Arc;
use std::time::{Duration, Instant};

use components::icon::{Icon, IconName};
use gpui::{Context, Global, Task, Window, div, prelude::*, relative};
use themes::{ActiveTheme as _, metrics};

use super::{Page, SettingsView};
use crate::process_stats::{self, Sample};

/// How often the readout reads the process while it is shown.
pub const READOUT_INTERVAL: Duration = Duration::from_secs(1);

/// The narrowest window that fits a row on one line: the nav, the section
/// label, the page padding, the label and value columns and a usable bar.
fn one_line_min_window() -> gpui::Pixels {
    metrics::LAYOUT_SETTINGS_NAV
        + metrics::LAYOUT_SETTINGS_LABEL
        + metrics::SPACE_9 * 2.0
        + metrics::LAYOUT_FIELD_XS
        + metrics::LAYOUT_FIELD_SM
        + metrics::LAYOUT_FIELD_MD
}

const BUDGET: &str = include_str!("../../tests/perf_budget.toml");

/// The limits the readout compares against, from the perf budget file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetLimits {
    /// `idle.mem_mb`.
    pub memory_mb: f64,
    /// `idle.cpu_pct`, % of one core.
    pub cpu_pct: f64,
    /// `idle.wakeups_per_s`, shown per minute.
    pub wakeups_per_min: f64,
    /// `scroll.frame_p99_ms`.
    pub frame_ms: f64,
}

impl BudgetLimits {
    /// Reads the `[limits]` of the perf budget file built into the app.
    pub fn from_budget() -> Self {
        Self {
            memory_mb: limit("idle.mem_mb"),
            cpu_pct: limit("idle.cpu_pct"),
            wakeups_per_min: limit("idle.wakeups_per_s") * 60.0,
            frame_ms: limit("scroll.frame_p99_ms"),
        }
    }
}

/// One `"<key>" = <number>` line of the budget file (0 when missing, which
/// the perf tests rule out).
fn limit(key: &str) -> f64 {
    BUDGET
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(k, _)| k.trim().trim_matches('"') == key)
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0.0)
}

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

/// One drawn row: its label, the value text, how full its bar is (0 to 1)
/// and whether the value is over its limit.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadoutRow {
    pub label: String,
    pub value: String,
    pub fraction: f32,
    pub over: bool,
    /// The value is a number (drawn in the mono face), not a status.
    pub numeric: bool,
}

/// The four rows of the readout: Memory, Idle CPU, Wakeups at idle and the
/// scroll frame budget.
pub fn readout_rows(r: &Readings, limits: &BudgetLimits, l: &i18n::Localizer) -> [ReadoutRow; 4] {
    let round = |v: f64, digits: i32| {
        let f = 10f64.powi(digits);
        (v * f).round() / f
    };
    let row = |label: String, reading: Reading, limit: f64, text: &dyn Fn(f64) -> String| {
        let numeric = matches!(reading, Reading::Value(_));
        let (value, fraction, over) = match reading {
            Reading::Value(v) => (
                text(v),
                if limit > 0.0 {
                    (v / limit).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                },
                v > limit,
            ),
            Reading::Measuring => (t!(l, "settings-readout-measuring").into_owned(), 0.0, false),
            Reading::NotOnPlatform => (
                t!(l, "settings-readout-not-on-platform").into_owned(),
                0.0,
                false,
            ),
        };
        ReadoutRow {
            label,
            value,
            fraction,
            over,
            numeric,
        }
    };
    [
        row(
            t!(l, "settings-readout-memory").into_owned(),
            r.memory_mb,
            limits.memory_mb,
            &|v| {
                t!(
                    l,
                    "settings-readout-mb",
                    value = round(v, 0),
                    limit = round(limits.memory_mb, 0)
                )
                .into_owned()
            },
        ),
        row(
            t!(l, "settings-readout-cpu").into_owned(),
            r.cpu_pct,
            limits.cpu_pct,
            &|v| {
                t!(
                    l,
                    "settings-readout-pct",
                    value = round(v, 2),
                    limit = round(limits.cpu_pct, 2)
                )
                .into_owned()
            },
        ),
        row(
            t!(l, "settings-readout-wakeups").into_owned(),
            r.wakeups_per_min,
            limits.wakeups_per_min,
            &|v| {
                t!(
                    l,
                    "settings-readout-per-min",
                    value = round(v, 0),
                    limit = round(limits.wakeups_per_min, 0)
                )
                .into_owned()
            },
        ),
        ReadoutRow {
            label: t!(l, "settings-readout-frame").into_owned(),
            value: t!(
                l,
                "settings-readout-ms-budget",
                limit = round(limits.frame_ms, 1)
            )
            .into_owned(),
            fraction: 0.0,
            over: false,
            numeric: true,
        },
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
            && !crate::idle_lock::is_locked(cx)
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

    /// The "Right now" section body: one row per budget.
    /// Rows lay out as the board's one line (label, bar, value) when the
    /// window is wide enough, else stacked.
    pub(super) fn readout_body(
        &self,
        window: &Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let stacked = window.viewport_size().width < one_line_min_window();
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let readings = cx
            .try_global::<PinnedReadout>()
            .map_or(self.readout.readings, |p| p.0);
        let rows = readout_rows(&readings, &BudgetLimits::from_budget(), l);
        let over_label = t!(l, "settings-readout-over").into_owned();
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
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_background)
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                let (fill, text) = if row.over {
                    (status.error, status.error)
                } else {
                    (status.success, colors.text)
                };
                let aria = if row.over {
                    [row.label.as_str(), row.value.as_str(), over_label.as_str()].join(", ")
                } else {
                    [row.label.as_str(), row.value.as_str()].join(", ")
                };
                let label = div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(!stacked, |d| d.flex_none().w(metrics::LAYOUT_FIELD_XS))
                    .text_color(colors.text_muted)
                    .child(row.label);
                let bar = div()
                    .h(metrics::SPACE_4)
                    .rounded(metrics::RADIUS_XS)
                    .border_1()
                    .border_color(colors.border)
                    .bg(tokens.bg_sunken)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(row.fraction))
                            .rounded(metrics::RADIUS_XS)
                            .bg(fill),
                    );
                let value = div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .flex_none()
                    .when(!stacked, |d| d.w(metrics::LAYOUT_FIELD_SM))
                    .when(row.numeric, |d| d.font_family("JetBrains Mono"))
                    .text_color(if row.numeric { text } else { colors.text_muted })
                    .when(row.over, |d| {
                        d.child(
                            Icon::new(IconName::Alert)
                                .size(metrics::ICON_SIZE_SM)
                                .color(status.error),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(row.value),
                    );
                let row_el = div()
                    .id(("settings-readout-row", i))
                    .text_size(metrics::FONT_SIZE_XS)
                    .aria_label(aria);
                if stacked {
                    // A narrow window: label and value on one line, the bar
                    // below at full width.
                    row_el
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_2)
                        .py(metrics::SPACE_2)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(metrics::SPACE_5)
                                .child(label)
                                .child(value),
                        )
                        .child(bar)
                } else {
                    row_el
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_5)
                        .h(metrics::LAYOUT_ROW_COMPACT)
                        .child(label)
                        .child(bar.flex_1().min_w_0())
                        .child(value)
                }
            }))
    }
}
