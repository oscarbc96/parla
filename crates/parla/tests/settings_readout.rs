//! The Advanced page's "Right now" budget readout: it samples the process
//! about once a second only while the page is on screen, and stops (no timer
//! left) when the page is left, the window is hidden or Settings closes.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowVisibility};
use i18n::LocalePref;
use parla::process_stats::Sample;
use parla::settings_window::{
    BudgetLimits, Page, Reading, Readings, ReadoutSampler, SettingsView, readings_between,
    readout_rows,
};
use settings::{ConfigPaths, SettingsStore};

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let p = paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
    });
    (dir, paths)
}

/// A fake process: every read is counted; each one reports 0.5 ms more CPU
/// and one more wakeup than the last.
fn fake_sampler(cx: &mut TestAppContext) -> Arc<AtomicU64> {
    let reads = Arc::new(AtomicU64::new(0));
    let r = reads.clone();
    cx.update(|cx| {
        cx.set_global(ReadoutSampler::new(move || {
            let n = r.fetch_add(1, Ordering::SeqCst) as f64;
            Some(Sample {
                memory_mb: 42.0,
                cpu_s: 0.0005 * n,
                wakeups: n,
            })
        }))
    });
    reads
}

fn open_on<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
    page: Page,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let path = paths.settings.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, _| parla::settings_window::view_on(path, "1.2.3".into(), page));
    vcx.run_until_parked();
    (view, vcx)
}

fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let b = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

fn seconds(vcx: &mut VisualTestContext, s: u64) {
    vcx.executor().advance_clock(Duration::from_secs(s));
    vcx.run_until_parked();
}

fn running(view: &gpui::Entity<SettingsView>, vcx: &mut VisualTestContext) -> bool {
    view.read_with(vcx, |v, _| v.readout_running())
}

#[gpui::test]
fn the_readout_samples_once_a_second_while_the_page_is_shown(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let reads = fake_sampler(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Advanced);
    assert!(running(&view, vcx), "the page is on screen");
    let first = reads.load(Ordering::SeqCst);
    assert_eq!(first, 1, "one read when the page shows");
    seconds(vcx, 3);
    assert_eq!(reads.load(Ordering::SeqCst), first + 3, "one read a second");
    assert!(vcx.debug_bounds("settings-readout").is_some());
    // The second read gives the CPU and wakeup rates.
    let r = view.read_with(vcx, |v, _| v.readout_readings());
    assert_eq!(r.memory_mb, Reading::Value(42.0));
    assert!(matches!(r.cpu_pct, Reading::Value(v) if (v - 0.05).abs() < 1e-6));
    if cfg!(windows) {
        assert_eq!(r.wakeups_per_min, Reading::NotOnPlatform);
    } else {
        assert!(matches!(r.wakeups_per_min, Reading::Value(v) if (v - 60.0).abs() < 1e-6));
    }
}

#[gpui::test]
fn leaving_the_page_stops_the_readout(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let reads = fake_sampler(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Advanced);
    assert!(running(&view, vcx));
    click(vcx, "settings-nav-general");
    assert!(!running(&view, vcx), "no timer once the page is left");
    let n = reads.load(Ordering::SeqCst);
    seconds(vcx, 10);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        n,
        "nothing is read off the page"
    );
    // Back on the page: it starts again.
    click(vcx, "settings-nav-advanced");
    assert!(running(&view, vcx));
    seconds(vcx, 2);
    assert_eq!(reads.load(Ordering::SeqCst), n + 3);
}

#[gpui::test]
fn no_timer_exists_when_the_page_is_not_shown(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let reads = fake_sampler(cx);
    let (view, vcx) = open_on(cx, &paths, Page::General);
    assert!(!running(&view, vcx), "another page: no readout timer");
    seconds(vcx, 30);
    assert_eq!(reads.load(Ordering::SeqCst), 0, "the process is never read");
    assert!(vcx.debug_bounds("settings-readout").is_none());
}

#[gpui::test]
fn hiding_the_window_stops_the_readout_and_showing_it_starts_it(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let reads = fake_sampler(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Advanced);
    assert!(running(&view, vcx));
    // Covered, minimised or on a sleeping display.
    vcx.simulate_visibility_change(WindowVisibility::Hidden);
    vcx.run_until_parked();
    assert!(!running(&view, vcx), "no timer while the window is hidden");
    let n = reads.load(Ordering::SeqCst);
    seconds(vcx, 10);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        n,
        "nothing is read while hidden"
    );
    vcx.simulate_visibility_change(WindowVisibility::Visible);
    vcx.run_until_parked();
    assert!(running(&view, vcx), "shown again: the readout resumes");
    seconds(vcx, 1);
    assert_eq!(reads.load(Ordering::SeqCst), n + 2);
}

#[gpui::test]
fn closing_settings_stops_the_readout(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let reads = fake_sampler(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Advanced);
    seconds(vcx, 1);
    // Only the window holds the view in the app.
    drop(view);
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    let n = reads.load(Ordering::SeqCst);
    assert!(n > 0);
    seconds(vcx, 10);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        n,
        "nothing is read after close"
    );
}

fn limits() -> BudgetLimits {
    BudgetLimits::from_budget()
}

#[test]
fn the_limits_come_from_the_perf_budget_file() {
    let l = limits();
    assert_eq!(l.memory_mb, 60.0);
    assert_eq!(l.cpu_pct, 0.1);
    assert_eq!(l.wakeups_per_min, 90.0, "1.5 wakeups/s");
    assert_eq!(l.frame_ms, 8.3, "the p99 scroll frame");
}

#[test]
fn rates_come_from_the_change_between_two_samples() {
    let a = Sample {
        memory_mb: 50.0,
        cpu_s: 1.0,
        wakeups: 100.0,
    };
    let b = Sample {
        memory_mb: 51.5,
        cpu_s: 1.002,
        wakeups: 102.0,
    };
    let first = readings_between(None, &a, Duration::ZERO, true);
    assert_eq!(first.memory_mb, Reading::Value(50.0));
    assert_eq!(first.cpu_pct, Reading::Measuring);
    assert_eq!(first.wakeups_per_min, Reading::Measuring);
    let r = readings_between(Some(&a), &b, Duration::from_secs(2), true);
    assert_eq!(r.memory_mb, Reading::Value(51.5));
    assert!(matches!(r.cpu_pct, Reading::Value(v) if (v - 0.1).abs() < 1e-9));
    assert!(matches!(r.wakeups_per_min, Reading::Value(v) if (v - 60.0).abs() < 1e-9));
    let none = readings_between(Some(&a), &b, Duration::from_secs(2), false);
    assert_eq!(none.wakeups_per_min, Reading::NotOnPlatform);
}

#[gpui::test]
fn rows_format_values_against_the_budget(cx: &mut TestAppContext) {
    let _ = setup(cx);
    let l = cx.update(|cx| i18n::gpui::localizer(cx));
    let ok = Readings {
        memory_mb: Reading::Value(41.6),
        cpu_pct: Reading::Value(0.04),
        wakeups_per_min: Reading::Value(12.0),
    };
    let rows = readout_rows(&ok, &limits(), &l);
    let text: Vec<(&str, &str)> = rows
        .iter()
        .map(|r| (r.label.as_str(), r.value.as_str()))
        .collect();
    assert_eq!(
        text,
        [
            ("Memory", "42 / 60 MB"),
            ("Idle CPU", "0.04 / 0.10%"),
            ("Wakeups at idle", "12 / 90 per min"),
            ("Scroll frame", "8.3 ms budget"),
        ]
    );
    assert!(rows.iter().all(|r| !r.over), "every value within budget");
    assert!((rows[0].fraction - 41.6 / 60.0).abs() < 1e-4);
    assert_eq!(rows[3].fraction, 0.0, "the frame row shows the budget only");

    let over = Readings {
        memory_mb: Reading::Value(150.0),
        cpu_pct: Reading::Value(2.5),
        wakeups_per_min: Reading::Value(300.0),
    };
    let rows = readout_rows(&over, &limits(), &l);
    assert!(
        rows[..3].iter().all(|r| r.over),
        "every measured value over"
    );
    assert!(rows[..3].iter().all(|r| r.fraction == 1.0), "a full bar");
    assert!(!rows[3].over);
    assert_eq!(rows[0].value, "150 / 60 MB");

    let pending = Readings {
        memory_mb: Reading::Measuring,
        cpu_pct: Reading::Measuring,
        wakeups_per_min: Reading::NotOnPlatform,
    };
    let rows = readout_rows(&pending, &limits(), &l);
    assert_eq!(rows[1].value, "Measuring…");
    assert_eq!(rows[2].value, "Not on this platform");
    assert!(rows.iter().all(|r| !r.over && r.fraction == 0.0));
}
