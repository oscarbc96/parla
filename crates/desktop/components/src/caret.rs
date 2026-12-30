//! The blinking text caret as a pure state machine: the platform blink rate,
//! and the opacity and next change time for a given time since the last input.
//! No clock, no timers and no GPUI state here; `text_input` arms one timer
//! from [`Frame::next`] only while a caret is drawn.

use std::time::Duration;

use themes::metrics::duration_fast;

/// The caret is solid after this long without input (rounded up to a whole
/// cycle so it stops on a visible frame).
pub const IDLE_STOP: Duration = Duration::from_secs(10);

/// A fade is drawn as this many opacity steps, so each one is a repaint.
pub const FADE_STEPS: u32 = 6;

/// How long the caret stays on and off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlinkRate {
    pub on: Duration,
    pub off: Duration,
}

impl BlinkRate {
    /// 530 ms on and 530 ms off, the macOS and GTK default.
    pub const DEFAULT: BlinkRate = BlinkRate {
        on: Duration::from_millis(530),
        off: Duration::from_millis(530),
    };

    /// From Windows' `GetCaretBlinkTime`: `u32::MAX` (INFINITE) means no
    /// blink, 0 an error (the default), else the half period in milliseconds.
    pub fn from_windows_ms(ms: u32) -> Option<BlinkRate> {
        match ms {
            u32::MAX => None,
            0 => Some(Self::DEFAULT),
            ms => {
                let d = Duration::from_millis(u64::from(ms));
                Some(BlinkRate { on: d, off: d })
            }
        }
    }

    /// From the `[Settings]` section of a GTK `settings.ini`:
    /// `gtk-cursor-blink=false` (or 0) turns blinking off, and
    /// `gtk-cursor-blink-time` is the full cycle in milliseconds.
    pub fn from_gtk_settings(ini: &str) -> Option<BlinkRate> {
        let mut in_settings = false;
        let mut blink = true;
        let mut cycle_ms: Option<u64> = None;
        for line in ini.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                in_settings = name.trim().eq_ignore_ascii_case("settings");
                continue;
            }
            if !in_settings {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            match key {
                "gtk-cursor-blink" => {
                    blink = !(value.eq_ignore_ascii_case("false") || value == "0");
                }
                "gtk-cursor-blink-time" => cycle_ms = value.parse().ok(),
                _ => {}
            }
        }
        if !blink {
            return None;
        }
        match cycle_ms {
            Some(ms) if ms >= 2 => {
                let half = Duration::from_millis(ms / 2);
                Some(BlinkRate {
                    on: half,
                    off: half,
                })
            }
            _ => Some(Self::DEFAULT),
        }
    }
}

/// What to draw now and when it next changes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub opacity: f32,
    /// Time to the next change, `None` when the caret is solid for good
    /// (until the next input).
    pub next: Option<Duration>,
}

fn smoothstep(p: f32) -> f32 {
    p * p * (3.0 - 2.0 * p)
}

/// The caret `elapsed` after the last input (or focus), blinking at `rate`.
pub fn frame(rate: BlinkRate, elapsed: Duration) -> Frame {
    let cycle = rate.on + rate.off;
    let solid = Frame {
        opacity: 1.0,
        next: None,
    };
    if cycle.is_zero() {
        return solid;
    }
    let cycle_ns = cycle.as_nanos();
    let stop_ns = IDLE_STOP.as_nanos().div_ceil(cycle_ns) * cycle_ns;
    let elapsed_ns = elapsed.as_nanos();
    if elapsed_ns >= stop_ns {
        return solid;
    }
    let on = rate.on.as_nanos();
    // At most half a phase, so each phase holds its level a while.
    let fade = duration_fast()
        .min(rate.on / 2)
        .min(rate.off / 2)
        .as_nanos();
    let t = elapsed_ns % cycle_ns;
    let fade_out_at = on - fade;
    let fade_in_at = cycle_ns - fade;
    // (opacity, nanoseconds to the next change)
    let (opacity, next) = if t < fade_out_at {
        (1.0, fade_out_at - t)
    } else if t < on {
        let (p, next) = step(t - fade_out_at, fade);
        (1.0 - smoothstep(p), next)
    } else if t < fade_in_at {
        (0.0, fade_in_at - t)
    } else {
        let (p, next) = step(t - fade_in_at, fade);
        (smoothstep(p), next)
    };
    let next = next.min(stop_ns - elapsed_ns).max(1);
    Frame {
        opacity,
        next: Some(Duration::from_nanos(next as u64)),
    }
}

/// Fade progress at `rel` ns into a fade of `fade` ns, quantized to
/// [`FADE_STEPS`] strictly intermediate levels, and the ns to the next step.
fn step(rel: u128, fade: u128) -> (f32, u128) {
    let steps = u128::from(FADE_STEPS);
    let width = (fade / steps).max(1);
    let k = (rel / width).min(steps - 1);
    let p = (k + 1) as f32 / (steps + 1) as f32;
    let next = if k == steps - 1 {
        fade - rel
    } else {
        (k + 1) * width - rel
    };
    (p, next)
}

/// The platform's caret blink rate, `None` when the system turns blinking off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaretBlink(pub Option<BlinkRate>);

impl gpui::Global for CaretBlink {}

/// The installed blink rate; the default when the host installed none.
pub fn caret_blink(cx: &gpui::App) -> Option<BlinkRate> {
    cx.try_global::<CaretBlink>()
        .map_or(Some(BlinkRate::DEFAULT), |g| g.0)
}

/// Installs the platform's blink rate.
pub fn set_caret_blink(cx: &mut gpui::App, rate: Option<BlinkRate>) {
    cx.set_global(CaretBlink(rate));
}
