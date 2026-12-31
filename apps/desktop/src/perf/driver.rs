//! Scripted scenarios for `mise run perf:measure`: the real
//! window on the synthetic `perf` workspace, driven through GPUI input, with
//! the process sampling itself. Each run writes `<out>/<scenario>.json`.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use domain::test_support::FakeProvider;
use domain::test_support::fixture::{conversation_id, member_id};
use domain::{ConversationId, Message, MessageId, MessageTs, ProviderEvent};
use futures::channel::oneshot;
use gpui::{
    App, AppContext as _, AsyncApp, Keystroke, Modifiers, MouseMoveEvent, Pixels, PlatformInput,
    Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, WindowHandle, point, px,
};

use crate::perf::presented::{Presented, await_present, set_draw_delay};
use crate::perf::report::{Report, Sample, dropped_pct, late_pct, percentile, sample};
use crate::perf::{frames_drawn, input_frames, process_start};
use crate::root_view::{Phase, RootView};

/// Longest a scenario waits for one frame before failing instead of hanging.
const FRAME_STALL: Duration = Duration::from_secs(10);

/// Scenarios `perf:measure` accepts.
pub const SCENARIOS: &[&str] = &[
    "idle",
    "idle-hidden",
    "emoji",
    "emoji-hidden",
    "scroll",
    "scroll-input",
    "hover-sweep",
    "split4",
    "type",
    "switch",
    "browse",
    "close",
    "call-video",
    "start",
    "start-cold",
    "soak",
];

#[derive(Clone, Debug)]
pub struct Options {
    pub scenario: String,
    /// Duration of the timed part (`idle`, `idle-hidden`, `scroll`, `type`).
    pub seconds: u64,
    /// Duration of the `soak` scenario.
    pub hours: f64,
    pub out: PathBuf,
    /// Workspaces the fixture registers: 1 (`perf`) or 3 (`perf3`).
    pub workspaces: usize,
    /// Set on the children a `start` run spawns.
    pub child: bool,
}

impl Options {
    /// `--perf-scenario <name> [--seconds <n>] [--hours <n>] [--workspaces <1|3>] [--out <dir>]`.
    pub fn from_args(args: &[String]) -> Option<Options> {
        let value = |flag: &str| {
            args.iter()
                .position(|a| a == flag)
                .and_then(|i| args.get(i + 1))
                .cloned()
        };
        let scenario = value("--perf-scenario")?;
        Some(Options {
            seconds: value("--seconds").and_then(|s| s.parse().ok()).unwrap_or(
                if scenario.starts_with("idle") || scenario.starts_with("emoji") {
                    300
                } else {
                    10
                },
            ),
            hours: value("--hours").and_then(|s| s.parse().ok()).unwrap_or(8.0),
            out: value("--out").map_or_else(|| PathBuf::from("target/perf"), PathBuf::from),
            workspaces: value("--workspaces")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1),
            child: args.iter().any(|a| a == "--perf-child"),
            scenario,
        })
    }
}

/// Points the app at the fixture and a scratch data and cache directory, so a
/// run never touches real data. Call before `parla::init`.
pub fn prepare_env(workspaces: usize) {
    if workspaces != 1 && workspaces != 3 {
        eprintln!("--workspaces takes 1 or 3");
        std::process::exit(2);
    }
    // SAFETY: called first thing in `main`, before any other thread exists.
    unsafe {
        std::env::set_var(
            "PARLA_FIXTURE",
            if workspaces == 3 { "perf3" } else { "perf" },
        );
        if std::env::var_os("PARLA_DATA_DIR").is_none() {
            let dir = std::env::temp_dir().join(format!("parla-perf-{}", std::process::id()));
            std::env::set_var("PARLA_DATA_DIR", dir.join("data"));
            std::env::set_var("PARLA_CACHE_DIR", dir.join("cache"));
        }
    }
}

/// `start` and `start-cold` need a warm store from an earlier launch: the
/// parent runs the app once to fill it, then once more to measure. Returns the
/// exit code when `opts` is such a parent run.
pub fn parent_if_needed(opts: &Options) -> Option<i32> {
    if opts.child || !opts.scenario.starts_with("start") {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("parla-perf-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let exe = std::env::current_exe().ok()?;
    let run = |scenario: &str| {
        std::process::Command::new(&exe)
            .args(["--perf-scenario", scenario, "--perf-child", "--out"])
            .arg(&opts.out)
            .env("PARLA_DATA_DIR", dir.join("data"))
            .env("PARLA_CACHE_DIR", dir.join("cache"))
            .status()
            .map(|s| s.code().unwrap_or(1))
            .unwrap_or(1)
    };
    let mut code = run("warm");
    if code == 0 {
        if opts.scenario == "start-cold" && !purge_os_file_cache() {
            eprintln!(
                "start-cold: the OS file cache could not be purged (needs `sudo purge`); this run is warm"
            );
        }
        code = run(&opts.scenario);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Some(code)
}

fn purge_os_file_cache() -> bool {
    cfg!(target_os = "macos")
        && std::process::Command::new("sudo")
            .args(["-n", "purge"])
            .status()
            .is_ok_and(|s| s.success())
}

type Window = WindowHandle<RootView>;

/// The app a scenario drives.
pub struct Env {
    cx: AsyncApp,
    window: Window,
    provider: Arc<FakeProvider>,
}

/// One drawn frame.
struct Frame {
    /// When GPUI started on it, before layout and paint. The right end for the
    /// distance between frames, the wrong one for how long something took to
    /// show: that is `presented.at`.
    start: Instant,
    presented: Presented,
}

/// How long a change took to show.
#[derive(Clone, Copy, Debug)]
pub struct Latency {
    /// Until GPUI started on the frame that shows it, in ms.
    pub to_frame_ms: f64,
    /// Until that frame was drawn and presented, in ms.
    pub shown_ms: f64,
}

impl Env {
    pub fn new(window: Window, provider: Arc<FakeProvider>, cx: AsyncApp) -> Env {
        Env {
            cx,
            window,
            provider,
        }
    }

    async fn sleep(&self, d: Duration) {
        self.cx.background_executor().timer(d).await;
    }

    /// Resolves with the next drawn frame, forcing one. A window
    /// that is hidden, covered or on a sleeping display draws nothing (the
    /// display link is stopped), so waiting without a limit would hang the run
    /// for good: give up after [`FRAME_STALL`] and say why.
    async fn next_frame(&mut self) -> Result<Frame, String> {
        let (tx, rx) = oneshot::channel();
        self.window
            .update(&mut self.cx, |_, window, _| {
                window.on_next_frame(move |window, _| {
                    let start = Instant::now();
                    await_present(move |presented| {
                        let _ = tx.send(Frame { start, presented });
                    });
                    // The draw that follows must render the root view.
                    window.refresh();
                });
                window.refresh();
            })
            .map_err(|_| "window closed".to_string())?;
        let stall = self.cx.background_executor().timer(FRAME_STALL);
        futures::pin_mut!(rx, stall);
        match futures::future::select(rx, stall).await {
            futures::future::Either::Left((frame, _)) => frame.map_err(|_| "window closed".into()),
            futures::future::Either::Right(_) => Err(format!(
                "no frame within {} s: is the window covered, minimized or on a sleeping display?",
                FRAME_STALL.as_secs()
            )),
        }
    }

    /// The session's state through `f`.
    fn read<R>(
        &mut self,
        f: impl FnOnce(&RootView, &crate::session::WorkspaceSession, &gpui::App) -> R,
    ) -> Option<R> {
        self.window
            .update(&mut self.cx, |root, _, cx| {
                let s = root.session()?;
                Some(f(root, s.read(cx), cx))
            })
            .ok()
            .flatten()
    }

    async fn wait_for(
        &mut self,
        what: &str,
        mut done: impl FnMut(&mut Env) -> bool,
    ) -> Result<(), String> {
        for _ in 0..6_000 {
            if done(self) {
                return Ok(());
            }
            self.sleep(Duration::from_millis(5)).await;
        }
        Err(format!("timed out waiting for {what}"))
    }

    async fn ready(&mut self) -> Result<(), String> {
        self.wait_for("the workspace", |e| {
            e.window
                .update(&mut e.cx, |root, _, cx| {
                    *root.phase() == Phase::Ready
                        && root
                            .session()
                            .is_some_and(|s| s.read(cx).state().conversations.len() >= 300)
                })
                .unwrap_or(false)
        })
        .await
    }

    /// Waits until all `n` workspaces are lean (`lean_after_minutes` plus a minute).
    async fn wait_lean(&mut self, n: usize) -> Result<(), String> {
        let limit = self.cx.update(|cx| {
            u64::from(
                cx.global::<settings::SettingsStore>()
                    .current()
                    .performance
                    .lean_after_minutes,
            )
        }) * 60
            + 60;
        for _ in 0..limit {
            let lean = self.cx.update(|cx| {
                let h = cx.try_global::<crate::workspaces::WorkspacesHandle>()?;
                let w = h.0.read(cx);
                let all = w.sessions().count() == n && w.sessions().all(|s| s.read(cx).is_lean());
                Some(all)
            });
            if lean == Some(true) {
                return Ok(());
            }
            self.sleep(Duration::from_secs(1)).await;
        }
        Err("workspaces did not go lean".into())
    }

    async fn open(&mut self, c: &str) -> Result<(), String> {
        let id = ConversationId(Arc::from(c));
        let (id2, id3) = (id.clone(), id.clone());
        self.window
            .update(&mut self.cx, move |root, _, cx| {
                if let Some(s) = root.session() {
                    s.update(cx, |s, cx| s.open(id2, cx));
                }
            })
            .map_err(|e| e.to_string())?;
        self.wait_for("the conversation", move |e| {
            e.read(|root, s, cx| {
                root.shown_conversation(cx) == Some(&id3)
                    && s.state()
                        .windows
                        .get(&id3)
                        .is_some_and(|w| !w.messages().is_empty())
            })
            .unwrap_or(false)
        })
        .await?;
        self.next_frame().await?;
        Ok(())
    }
}

fn posted(conversation: &str, n: u64) -> (ProviderEvent, MessageTs) {
    let ts = MessageTs(Arc::from(format!(
        "{}.{:06}",
        1_900_000_000 + n,
        n % 1_000_000
    )));
    let mut m = Message::new(
        MessageId {
            conversation: ConversationId(Arc::from(conversation)),
            ts: ts.clone(),
        },
        Some(domain::UserId(Arc::from(member_id(1 + (n % 50) as usize)))),
        Arc::from("deploy is *green* <https://example.com/p/1|link> :tada:"),
    );
    m.plain = m.text.clone();
    (ProviderEvent::MessagePosted(m), ts)
}

fn report(opts: &Options, scenario: &str, seconds: f64, metrics: &[(&str, f64)]) -> Report {
    let cmd = |prog: &str, args: &[&str]| {
        std::process::Command::new(prog)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let _ = opts;
    Report {
        scenario: scenario.into(),
        commit: cmd("git", &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".into()),
        os: std::env::consts::OS.into(),
        machine: cmd("sysctl", &["-n", "machdep.cpu.brand_string"])
            .unwrap_or_else(|| std::env::consts::ARCH.into()),
        seconds,
        metrics: metrics
            .iter()
            .filter(|(_, v)| v.is_finite())
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect(),
    }
}

fn cpu_pct(a: Sample, b: Sample, secs: f64) -> f64 {
    (b.cpu_s - a.cpu_s) / secs * 100.0
}

/// Idle windows a run measures at most. Input during a window (a hover, a
/// focus change: a person using the machine) is not idle work, but it costs
/// wakeups: the frame that answers it keeps the display link ticking through
/// its idle grace, about 60 wakeups at 120 Hz, which is 1/s over a 60 s
/// window. Such a window is measured again.
const IDLE_ATTEMPTS: usize = 3;

/// Time without input and without a drawn frame before an idle window
/// starts: covers the display link's idle grace and the window server's
/// follow-up (occlusion, key window) after the last input.
const IDLE_SETTLE: Duration = Duration::from_secs(2);

/// Settle periods that may see input or frames before the window starts
/// anyway. Twenty seconds outlast the caret blink after a focus change
/// (`components::caret::IDLE_STOP`, rounded up to a whole cycle), which
/// draws without any input: a window that becomes key at launch blinks the
/// focused composer's caret for about ten seconds.
const IDLE_SETTLE_TRIES: usize = 10;

/// Whether a settle period was quiet: no input and no frame drawn. Frames
/// that follow input with no input of their own (the caret blinking after a
/// focus change) are the app's answer to that input, not idle work.
fn idle_settled(inputs: u64, frames: u64) -> bool {
    inputs == 0 && frames == 0
}

/// Whether the idle scenario measures another window, given the input events
/// each window so far saw: only after input, and at most `attempts` windows.
fn measure_idle_again(inputs: &[u64], attempts: usize) -> bool {
    inputs.len() < attempts && inputs.last().is_some_and(|&n| n > 0)
}

/// The window the idle scenario reports: the first one without input, else
/// the one with the least.
fn pick_idle_window(inputs: &[u64]) -> usize {
    inputs.iter().position(|&n| n == 0).unwrap_or_else(|| {
        (0..inputs.len())
            .min_by_key(|&i| (inputs[i], i))
            .unwrap_or(0)
    })
}

/// One measured idle window.
struct IdleWindow {
    a: Sample,
    b: Sample,
    dt: f64,
    frames: u64,
    input_frames: u64,
    inputs: u64,
}

async fn idle(env: &mut Env, opts: &Options, hidden: bool) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    if hidden {
        env.window
            .update(&mut env.cx, |_, window, _| window.minimize_window())
            .map_err(|e| e.to_string())?;
    }
    if hidden && opts.workspaces > 1 {
        // The row measures lean workspaces: wait for every timer to fire.
        env.wait_lean(opts.workspaces).await?;
    }
    // A focus change is input even when it draws no frame (a covered window).
    let activations = Rc::new(Cell::new(0u64));
    let _activation = {
        let seen = activations.clone();
        env.window
            .update(&mut env.cx, move |_, window, cx| {
                cx.observe_window_activation(window, move |_, _, _| seen.set(seen.get() + 1))
            })
            .map_err(|e| e.to_string())?
    };
    let inputs = || input_frames() + activations.get();
    let mut windows: Vec<IdleWindow> = Vec::new();
    loop {
        for _ in 0..IDLE_SETTLE_TRIES {
            let (n, f) = (inputs(), frames_drawn());
            env.sleep(IDLE_SETTLE).await;
            let (n, f) = (inputs() - n, frames_drawn() - f);
            if idle_settled(n, f) {
                break;
            }
            eprintln!(
                "{}: settling ({f} frames, {n} input events in {} s)",
                opts.scenario,
                IDLE_SETTLE.as_secs()
            );
        }
        let (a, f0, i0, n0, t0) = (
            sample().ok_or("no process sampler on this OS")?,
            frames_drawn(),
            input_frames(),
            inputs(),
            Instant::now(),
        );
        env.sleep(Duration::from_secs(opts.seconds)).await;
        let (b, f1, i1, n1, dt) = (
            sample().ok_or("sampler")?,
            frames_drawn(),
            input_frames(),
            inputs(),
            t0.elapsed().as_secs_f64(),
        );
        windows.push(IdleWindow {
            a,
            b,
            dt,
            frames: f1 - f0,
            input_frames: i1 - i0,
            inputs: n1 - n0,
        });
        let seen: Vec<u64> = windows.iter().map(|w| w.inputs).collect();
        if !measure_idle_again(&seen, IDLE_ATTEMPTS) {
            break;
        }
        eprintln!(
            "{}: input during the window ({} events), measuring again",
            opts.scenario,
            n1 - n0
        );
    }
    let seen: Vec<u64> = windows.iter().map(|w| w.inputs).collect();
    let w = &windows[pick_idle_window(&seen)];
    Ok(report(
        opts,
        &opts.scenario,
        w.dt,
        &[
            ("mem_mb", w.b.memory_mb),
            ("cpu_pct", cpu_pct(w.a, w.b, w.dt)),
            ("wakeups_per_s", (w.b.wakeups - w.a.wakeups) / w.dt),
            // Frames that answer a person using the machine during the run (a
            // hover, a focus change) are reported apart: they are not idle work.
            ("frames", (w.frames - w.input_frames) as f64),
            ("frames_after_input", w.input_frames as f64),
        ],
    ))
}

/// Animated emoji: 30 animated custom emoji (three messages of ten) visible in
/// the shown conversation. `hidden` minimizes the window first, so animation
/// must stop (zero frames, idle CPU).
async fn emoji(env: &mut Env, opts: &Options, hidden: bool) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    for n in 0..3u64 {
        let (mut ev, _) = posted(&conversation_id(0), 900 + n);
        if let ProviderEvent::MessagePosted(m) = &mut ev {
            m.text = Arc::from(":party: ".repeat(10).trim_end());
            m.plain = m.text.clone();
        }
        env.provider.push_event(ev);
    }
    // Let the messages arrive, the GIFs load and start playing.
    env.sleep(Duration::from_secs(3)).await;
    if hidden {
        env.window
            .update(&mut env.cx, |_, window, _| window.minimize_window())
            .map_err(|e| e.to_string())?;
        env.sleep(Duration::from_secs(2)).await;
    }
    let (a, f0, t0) = (
        sample().ok_or("no process sampler on this OS")?,
        frames_drawn(),
        Instant::now(),
    );
    env.sleep(Duration::from_secs(opts.seconds)).await;
    let (b, f1, dt) = (
        sample().ok_or("sampler")?,
        frames_drawn(),
        t0.elapsed().as_secs_f64(),
    );
    Ok(report(
        opts,
        &opts.scenario,
        dt,
        &[
            ("mem_mb", b.memory_mb),
            ("cpu_pct", cpu_pct(a, b, dt)),
            ("wakeups_per_s", (b.wakeups - a.wakeups) / dt),
            ("frames_per_s", (f1 - f0) as f64 / dt),
        ],
    ))
}

/// The video of a two-person call ([`crate::perf::call_video`]).
async fn call_video(env: &mut Env, opts: &Options) -> Result<Report, String> {
    let call = crate::perf::call_video::CallVideo::start(&mut env.cx).await?;
    // The first pictures, the codecs' warm-up and the window's animation.
    env.sleep(Duration::from_secs(3)).await;
    let (a, c0, t0) = (
        sample().ok_or("no process sampler on this OS")?,
        call.counts(&mut env.cx),
        Instant::now(),
    );
    env.sleep(Duration::from_secs(opts.seconds)).await;
    let (b, c1, dt) = (
        sample().ok_or("sampler")?,
        call.counts(&mut env.cx),
        t0.elapsed().as_secs_f64(),
    );
    if c1.decoded == c0.decoded || c1.renders == c0.renders {
        return Err("no video was drawn: is the window covered or the display asleep?".into());
    }
    Ok(report(
        opts,
        "call-video",
        dt,
        &[
            ("mem_mb", b.memory_mb),
            ("cpu_pct", cpu_pct(a, b, dt)),
            ("wakeups_per_s", (b.wakeups - a.wakeups) / dt),
            ("decoded_per_s", (c1.decoded - c0.decoded) as f64 / dt),
            ("pictures_per_s", (c1.pictures - c0.pictures) as f64 / dt),
            ("frames_per_s", (c1.renders - c0.renders) as f64 / dt),
        ],
    ))
}

/// Draw-time and key-to-present p95/p99 in ms from GPUI's frame profiler.
/// The profiler (`gpui/profiler`) sits behind the `frame-profiler`
/// feature (it adds memory for its histograms); without it the frame metrics are absent from the report and
/// `perf_check` skips their limits.
#[cfg(feature = "frame-profiler")]
fn draw_percentiles(window: &Window, cx: &mut AsyncApp, key_to_present: bool) -> (f64, f64) {
    window
        .update(cx, |_, window, _| {
            let s = window.frame_duration_snapshot();
            let h = if key_to_present {
                &s.dirty_to_present_histogram
            } else {
                &s.draw_duration_histogram
            };
            (
                h.value_at_percentile(95.0) as f64 / 1e6,
                h.value_at_percentile(99.0) as f64 / 1e6,
            )
        })
        .unwrap_or((f64::NAN, f64::NAN))
}

#[cfg(not(feature = "frame-profiler"))]
fn draw_percentiles(_: &Window, _: &mut AsyncApp, _: bool) -> (f64, f64) {
    (f64::NAN, f64::NAN)
}

/// Clears the profiler's frame statistics before a measured run.
fn reset_frame_stats(window: &mut gpui::Window) {
    #[cfg(feature = "frame-profiler")]
    window.reset_debug_frame_overlay_stats();
    #[cfg(not(feature = "frame-profiler"))]
    let _ = window;
}

/// Re-arms a next-frame callback on every frame while `alive` is set, so the
/// platform keeps delivering frame requests.
fn keep_frames_coming(window: &mut gpui::Window, alive: Rc<Cell<bool>>) {
    window.on_next_frame(move |window, _| {
        if alive.get() {
            keep_frames_coming(window, alive);
        }
    });
}

async fn scroll(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    // design: allow synthetic scroll position inside the perf harness window, not UI chrome
    let m = env.fling(opts, point(px(700.0), px(300.0))).await?;
    Ok(report(opts, "scroll", m.seconds, &m.values))
}

/// What a fling measured.
struct Fling {
    seconds: f64,
    values: [(&'static str, f64); 5],
}

impl Env {
    /// One wheel event at `at`.
    fn wheel(&mut self, at: Point<Pixels>, dy: f32) -> Result<(), String> {
        self.window
            .update(&mut self.cx, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: at,
                        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .map_err(|e| e.to_string())
    }

    /// Scrolls what is under `at` up and down for `opts.seconds`, one event a
    /// frame.
    async fn fling(&mut self, opts: &Options, at: Point<Pixels>) -> Result<Fling, String> {
        self.window
            .update(&mut self.cx, |_, window, _| reset_frame_stats(window))
            .map_err(|e| e.to_string())?;
        let (a, t0) = (
            sample().ok_or("no process sampler on this OS")?,
            Instant::now(),
        );
        let mut intervals = Vec::new();
        let mut last = Instant::now();
        let mut up = true;
        // A fling requests a frame after every frame. On macOS GPUI parks the
        // display link when a frame leaves nothing pending, and restarting it
        // for the next scroll event costs up to a vsync, which would count as
        // a dropped frame although the app drew in time. Keep the link running
        // for the measured run, as momentum scrolling does.
        let alive = Rc::new(Cell::new(true));
        {
            let alive = alive.clone();
            self.window
                .update(&mut self.cx, |_, window, _| {
                    keep_frames_coming(window, alive)
                })
                .map_err(|e| e.to_string())?;
        }
        while t0.elapsed() < Duration::from_secs(opts.seconds) {
            self.wheel(at, if up { 100.0 } else { -100.0 })?;
            let t = self.next_frame().await?.start;
            intervals.push(t.duration_since(last).as_secs_f64() * 1e3);
            last = t;
            // Fling up through the history, then back down, for the whole run.
            if intervals.len() % 600 == 0 {
                up = !up;
            }
        }
        alive.set(false);
        let (b, dt) = (sample().ok_or("sampler")?, t0.elapsed().as_secs_f64());
        let (p95, p99) = draw_percentiles(&self.window, &mut self.cx, false);
        Ok(Fling {
            seconds: dt,
            values: [
                ("mem_mb", b.memory_mb),
                ("cpu_pct", cpu_pct(a, b, dt)),
                ("frame_p95_ms", p95),
                ("frame_p99_ms", p99),
                ("dropped_pct", dropped_pct(&intervals, refresh_ms())),
            ],
        })
    }

    fn keystroke(&mut self, key: &str) -> Result<(), String> {
        // Not `WindowHandle::update`: see `typing`.
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                if let Ok(k) = Keystroke::parse_with_os(key, cx.platform_info().os) {
                    window.dispatch_keystroke(k, cx);
                }
            })
            .map_err(|e| e.to_string())
    }

    /// Splits the window in four and returns a point in the first pane, after
    /// checking that the wheel there scrolls that pane alone.
    pub async fn prepare_split4(&mut self) -> Result<Point<Pixels>, String> {
        self.split_in_four().await?;
        // Inside the top left pane: right of the sidebar, above the middle.
        let size = self
            .window
            .update(&mut self.cx, |_, window, _| window.viewport_size())
            .map_err(|e| e.to_string())?;
        let at = point(size.width * 0.35, size.height * 0.3);
        let before = self.pane_tops()?;
        self.wheel(at, 400.0)?;
        self.next_frame().await?;
        self.next_frame().await?;
        let after = self.pane_tops()?;
        let moved: Vec<usize> = (0..before.len())
            .filter(|&i| before[i] != after[i])
            .collect();
        if moved != [0] {
            return Err(format!(
                "the wheel moved panes {moved:?}, not the first one"
            ));
        }
        Ok(at)
    }

    /// Four panes in a 2 x 2 grid, a conversation in each, made with the keys
    /// a user presses.
    async fn split_in_four(&mut self) -> Result<(), String> {
        let (right, down, left) = if cfg!(target_os = "macos") {
            ("cmd-d", "cmd-shift-d", "cmd-alt-left")
        } else {
            ("ctrl-alt-d", "ctrl-alt-shift-d", "ctrl-alt-left")
        };
        self.window
            .update(&mut self.cx, |root, window, cx| {
                root.focus_pane(crate::root_view::Pane::Composer, window, cx)
            })
            .map_err(|e| e.to_string())?;
        for (n, keys) in [vec![right], vec![down], vec![left, down]]
            .into_iter()
            .enumerate()
        {
            for key in keys {
                self.next_frame().await?;
                self.keystroke(key)?;
            }
            // A split opens the quick switcher on the new pane.
            self.next_frame().await?;
            self.keystroke("escape")?;
            self.open(&conversation_id(n + 1)).await?;
        }
        let filled = self
            .window
            .update(&mut self.cx, |root, _, cx| {
                root.split_timelines(cx).into_iter().flatten().count()
            })
            .map_err(|e| e.to_string())?;
        if filled != SPLIT4_PANES {
            return Err(format!(
                "{filled} of {SPLIT4_PANES} panes show a conversation"
            ));
        }
        Ok(())
    }

    /// The first message on screen in each pane, in reading order.
    fn pane_tops(&mut self) -> Result<Vec<Option<MessageId>>, String> {
        self.window
            .update(&mut self.cx, |root, _, cx| {
                root.split_timelines(cx)
                    .into_iter()
                    .map(|t| t.and_then(|t| t.read(cx).top_message()))
                    .collect()
            })
            .map_err(|e| e.to_string())
    }

    /// Footprint once the window has stopped changing.
    async fn settled_mem_mb(&mut self) -> Result<f64, String> {
        self.sleep(SPLIT_SETTLE).await;
        self.next_frame().await?;
        Ok(sample().ok_or("no process sampler on this OS")?.memory_mb)
    }
}

const SPLIT4_PANES: usize = 4;

/// Time for the panes to slide in, their pictures to load and the allocator to
/// settle before a footprint is read.
const SPLIT_SETTLE: Duration = Duration::from_secs(5);

/// Four panes, a conversation in each, one of them scrolled: what a split
/// window costs, and what each pane after the first adds to the footprint.
async fn split4(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    let one = env.settled_mem_mb().await?;
    let at = env.prepare_split4().await?;
    let four = env.settled_mem_mb().await?;
    let m = env.fling(opts, at).await?;
    let mut metrics = m.values.to_vec();
    metrics.extend([
        ("mem_one_pane_mb", one),
        ("mem_four_panes_mb", four),
        (
            "mem_per_pane_mb",
            per_extra_pane_mb(one, four, SPLIT4_PANES),
        ),
    ]);
    Ok(report(opts, "split4", m.seconds, &metrics))
}

/// Scroll events at about 120 Hz with no armed next-frame callback: the only
/// demand for a frame is the event itself, as with a real trackpad. A frame
/// that leaves nothing pending parks the display link on macOS, so this
/// measures what a user sees when the link has to be running (or restarted)
/// for each event. Reports the interval between presented frames.
async fn scroll_input(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    env.window
        .update(&mut env.cx, |_, window, _| reset_frame_stats(window))
        .map_err(|e| e.to_string())?;
    let (a, t0) = (
        sample().ok_or("no process sampler on this OS")?,
        Instant::now(),
    );
    // For each event: when it was sent and when the frame it caused started.
    let frames: Rc<RefCell<Vec<(Instant, Instant)>>> = Rc::default();
    let mut up = true;
    let mut sent = 0u64;
    while t0.elapsed() < Duration::from_secs(opts.seconds) {
        let dy = if up { 100.0 } else { -100.0 };
        let frames = frames.clone();
        let at = Instant::now();
        env.window
            .update(&mut env.cx, |_, window, cx| {
                // Observes the frame this event causes; no `refresh`.
                window.on_next_frame(move |_, _| frames.borrow_mut().push((at, Instant::now())));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        // design: allow synthetic scroll position inside the perf harness window, not UI chrome
                        position: point(px(700.0), px(300.0)),
                        delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                        source: ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .map_err(|e| e.to_string())?;
        sent += 1;
        if sent.is_multiple_of(600) {
            up = !up;
        }
        env.sleep(Duration::from_micros(8333)).await;
    }
    let (b, dt) = (sample().ok_or("sampler")?, t0.elapsed().as_secs_f64());
    let frames = frames.borrow();
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let latencies: Vec<f64> = frames
        .iter()
        .map(|(s, f)| ms(f.duration_since(*s)))
        .collect();
    let gaps: Vec<f64> = frames
        .windows(2)
        .map(|w| ms(w[1].0.duration_since(w[0].0)))
        .collect();
    let intervals: Vec<f64> = frames
        .windows(2)
        .map(|w| ms(w[1].1.duration_since(w[0].1)))
        // Several events can arm callbacks for the same frame: count it once.
        .filter(|ms| *ms > 2.0)
        .collect();
    let drawn = intervals.len() + 1;
    let refresh = refresh_ms();
    let (p95, p99) = draw_percentiles(&env.window, &mut env.cx, false);
    Ok(report(
        opts,
        "scroll-input",
        dt,
        &[
            ("mem_mb", b.memory_mb),
            ("cpu_pct", cpu_pct(a, b, dt)),
            ("frame_p95_ms", p95),
            ("frame_p99_ms", p99),
            // The frame cadence follows the input cadence (the timer that
            // sends events runs slower than 120 Hz), so these describe the
            // run; `dropped_pct` judges each event against the next vsync.
            ("refresh_hz", refresh.map_or(f64::NAN, |r| 1000.0 / r)),
            ("input_gap_p50_ms", percentile(&gaps, 50.0)),
            ("frames_per_s", drawn as f64 / dt),
            ("interval_p95_ms", percentile(&intervals, 95.0)),
            ("event_to_frame_p99_ms", percentile(&latencies, 99.0)),
            ("cpu_ms_per_frame", (b.cpu_s - a.cpu_s) * 1e3 / drawn as f64),
            ("dropped_pct", late_pct(&latencies, refresh)),
        ],
    ))
}

/// The pointer sweeps the sidebar and the timeline at about 120 Hz, then rests
/// on a row: what hover feedback costs while moving, and that it stops.
async fn hover_sweep(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    fn move_to(env: &mut Env, x: f32, y: f32) -> Result<(), String> {
        env.window
            .update(&mut env.cx, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        // design: allow synthetic pointer position inside the perf harness window, not UI chrome
                        position: point(px(x), px(y)),
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    }),
                    cx,
                );
            })
            .map_err(|e| e.to_string())
    }
    let (a, f0, t0) = (
        sample().ok_or("no process sampler on this OS")?,
        frames_drawn(),
        Instant::now(),
    );
    let mut step = 0u32;
    while t0.elapsed() < Duration::from_secs(opts.seconds) {
        // Down the sidebar, then down the timeline, 4 px an event.
        let x = if (step / 140).is_multiple_of(2) {
            180.0
        } else {
            700.0
        };
        move_to(env, x, 80.0 + (step % 140) as f32 * 4.0)?;
        step += 1;
        env.sleep(Duration::from_micros(8333)).await;
    }
    let (b, f1, dt) = (
        sample().ok_or("sampler")?,
        frames_drawn(),
        t0.elapsed().as_secs_f64(),
    );
    move_to(env, 180.0, 200.0)?;
    env.sleep(Duration::from_secs(1)).await;
    let (c, f2, t1) = (sample().ok_or("sampler")?, frames_drawn(), Instant::now());
    env.sleep(Duration::from_secs(opts.seconds)).await;
    let (d, f3, rest) = (
        sample().ok_or("sampler")?,
        frames_drawn(),
        t1.elapsed().as_secs_f64(),
    );
    Ok(report(
        opts,
        "hover-sweep",
        dt,
        &[
            ("mem_mb", b.memory_mb),
            ("cpu_pct", cpu_pct(a, b, dt)),
            ("frames_per_s", (f1 - f0) as f64 / dt),
            ("rest_cpu_pct", cpu_pct(c, d, rest)),
            ("rest_frames_per_s", (f3 - f2) as f64 / rest),
        ],
    ))
}

async fn typing(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    env.window
        .update(&mut env.cx, |root, window, cx| {
            root.perf_prepare_composer(&"x".repeat(500), window, cx)
        })
        .map_err(|e| e.to_string())?;
    env.next_frame().await?;
    env.window
        .update(&mut env.cx, |_, window, _| reset_frame_stats(window))
        .map_err(|e| e.to_string())?;
    let (a, t0) = (
        sample().ok_or("no process sampler on this OS")?,
        Instant::now(),
    );
    for i in 0..(opts.seconds * 10) {
        let key = char::from(b'a' + (i % 26) as u8).to_string();
        // Not `WindowHandle::update`: key handlers update the root view, which
        // that call would hold leased.
        env.cx
            .update_window(env.window.into(), |_, window, cx| {
                if let Ok(k) = Keystroke::parse_with_os(&key, cx.platform_info().os) {
                    window.dispatch_keystroke(k, cx);
                }
            })
            .map_err(|e| e.to_string())?;
        env.sleep(Duration::from_millis(100)).await;
    }
    let (b, dt) = (sample().ok_or("sampler")?, t0.elapsed().as_secs_f64());
    let (p95, p99) = draw_percentiles(&env.window, &mut env.cx, true);
    Ok(report(
        opts,
        "type",
        dt,
        &[
            ("mem_mb", b.memory_mb),
            ("cpu_pct", cpu_pct(a, b, dt)),
            ("frame_p95_ms", p95),
            ("frame_p99_ms", p99),
        ],
    ))
}

impl Env {
    /// Starts every timed change at the same point of the frame cycle, right
    /// after a frame that changed nothing. Started right after the last change
    /// was drawn, the wait for the next refresh would be shorter by as much as
    /// that draw took, and a cost every change pays would cancel out.
    async fn settle(&mut self) -> Result<(), String> {
        self.sleep(Duration::from_millis(50)).await;
        self.next_frame().await.map(|_| ())
    }

    /// Draws frames until one shows what `done` looks for.
    async fn time_shown(
        &mut self,
        t0: Instant,
        done: impl Fn(&ConversationId, &MessageTs) -> bool,
    ) -> Result<Latency, String> {
        let ms = |t: Instant| t.duration_since(t0).as_secs_f64() * 1e3;
        loop {
            let frame = self.next_frame().await?;
            let shown = frame.presented.shown.as_ref();
            if shown.is_some_and(|(c, newest)| done(c, newest)) {
                return Ok(Latency {
                    to_frame_ms: ms(frame.start),
                    shown_ms: ms(frame.presented.at),
                });
            }
        }
    }

    /// `rounds` switches between eight conversations opened before.
    pub async fn time_switches(&mut self, rounds: usize) -> Result<Vec<Latency>, String> {
        let convs: Vec<String> = (0..8).map(conversation_id).collect();
        for c in &convs {
            self.open(c).await?;
        }
        let mut out = Vec::new();
        for round in 0..rounds {
            let id = ConversationId(Arc::from(convs[round % convs.len()].as_str()));
            self.settle().await?;
            let t0 = Instant::now();
            let id2 = id.clone();
            self.window
                .update(&mut self.cx, move |root, _, cx| {
                    if let Some(s) = root.session() {
                        s.update(cx, |s, cx| s.open(id2, cx));
                    }
                })
                .map_err(|e| e.to_string())?;
            out.push(self.time_shown(t0, |c, _| *c == id).await?);
        }
        Ok(out)
    }

    /// `rounds` live messages to the conversation on screen, from the socket
    /// frame to the painted row.
    pub async fn time_events(&mut self, rounds: u64) -> Result<Vec<Latency>, String> {
        let shown = conversation_id(7);
        self.open(&shown).await?;
        let mut out = Vec::new();
        for n in 0..rounds {
            let (ev, ts) = posted(&shown, n);
            self.settle().await?;
            let t0 = Instant::now();
            self.provider.push_event(ev);
            out.push(self.time_shown(t0, |_, newest| *newest == ts).await?);
        }
        Ok(out)
    }
}

async fn switch(env: &mut Env, opts: &Options) -> Result<Report, String> {
    let switches = env.time_switches(40).await?;
    let events = env.time_events(40).await?;
    let p95 = |of: &[Latency], f: fn(&Latency) -> f64| {
        percentile(&of.iter().map(f).collect::<Vec<_>>(), 95.0)
    };
    let b = sample().ok_or("no process sampler on this OS")?;
    Ok(report(
        opts,
        "switch",
        0.0,
        &[
            ("mem_mb", b.memory_mb),
            ("latency_ms", p95(&switches, |l| l.shown_ms)),
            ("event_latency_ms", p95(&events, |l| l.shown_ms)),
            // Without the draw: the wait for the display is most of it.
            ("latency_to_frame_ms", p95(&switches, |l| l.to_frame_ms)),
            ("event_latency_to_frame_ms", p95(&events, |l| l.to_frame_ms)),
        ],
    ))
}

/// One reading of the `browse` scenario.
#[derive(Clone, Copy, Debug)]
struct Mark {
    mem_mb: f64,
    heap_mb: f64,
    images_mb: f64,
    windows: usize,
    threads: usize,
    /// Windows AppKit holds, closed ones included until freed.
    ns_windows: usize,
}

/// Windows AppKit still holds (closed ones included until deallocated).
#[cfg(target_os = "macos")]
fn ns_windows() -> usize {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let Some(class) = AnyClass::get(c"NSApplication") else {
        return 0;
    };
    // SAFETY: plain AppKit getters on the main thread (the driver runs there).
    unsafe {
        let app: *mut AnyObject = msg_send![class, sharedApplication];
        let windows: *mut AnyObject = msg_send![app, windows];
        msg_send![windows, count]
    }
}

#[cfg(not(target_os = "macos"))]
fn ns_windows() -> usize {
    0
}

/// Conversations one `browse` round opens.
const BROWSE_CONVERSATIONS: usize = 60;

/// Rounds of browse-then-close: growth that repeats every round is a leak,
/// growth only in the first is a cache filling to its cap.
const BROWSE_ROUNDS: usize = 3;

impl Env {
    /// Footprint, live heap, decoded images and the session's message and
    /// thread windows; also saves `footprint` and `vmmap -summary` output as
    /// `browse-<label>.txt` next to the report, for the region breakdown.
    async fn mark(&mut self, opts: &Options, label: &str) -> Result<Mark, String> {
        // Let deferred drops and the allocator settle, then draw once.
        self.sleep(Duration::from_secs(3)).await;
        let _ = self.next_frame().await;
        let (windows, threads) = self
            .read(|_, s, _| (s.state().windows.len(), s.state().threads.len()))
            .unwrap_or_default();
        let images_mb = self.cx.update(|cx| {
            cx.try_global::<media::ImageCaches>()
                .map_or(0.0, |c| c.used_bytes() as f64 / 1e6)
        });
        let m = Mark {
            mem_mb: sample().ok_or("no process sampler on this OS")?.memory_mb,
            heap_mb: crate::perf::live_heap() as f64 / 1e6,
            images_mb,
            windows,
            threads,
            ns_windows: ns_windows(),
        };
        eprintln!("browse {label}: {m:?}");
        if cfg!(target_os = "macos") {
            let pid = std::process::id().to_string();
            let mut text = String::new();
            for (prog, args) in [
                ("footprint", vec![pid.as_str()]),
                ("vmmap", vec!["-summary", pid.as_str()]),
                (
                    "sh",
                    vec![
                        "-c",
                        &format!("vmmap {pid} | grep -E '^IOSurface|^IOAccelerator'"),
                    ],
                ),
            ] {
                if let Ok(o) = std::process::Command::new(prog).args(&args).output() {
                    text.push_str(&String::from_utf8_lossy(&o.stdout));
                }
            }
            let _ = std::fs::create_dir_all(&opts.out);
            let _ = std::fs::write(opts.out.join(format!("browse-{label}.txt")), text);
        }
        Ok(m)
    }
}

/// Browsing, then closing everything: opens [`BROWSE_CONVERSATIONS`]
/// conversations, a thread, a profile, a search and a conversation pop-out,
/// closes them and goes back to the first conversation; [`BROWSE_ROUNDS`]
/// times. Reports the footprint before, after the first round and after the
/// last, so a leak (growth every round) and a filling cache (growth once)
/// tell apart.
async fn browse(env: &mut Env, opts: &Options) -> Result<Report, String> {
    // `PARLA_PERF_BROWSE=convs,thread,profile,search,popout` (the default: all)
    // picks the steps, to attribute growth to one of them.
    let steps = std::env::var("PARLA_PERF_BROWSE")
        .unwrap_or_else(|_| "convs,thread,profile,search,popout".into());
    let step = |name: &str| steps.split(',').any(|s| s == name);
    let first = conversation_id(0);
    env.open(&first).await?;
    let start = env.mark(opts, "start").await?;
    let mut after = Vec::new();
    for round in 0..BROWSE_ROUNDS {
        for i in (0..BROWSE_CONVERSATIONS).filter(|_| step("convs")) {
            env.open(&conversation_id((round * 7 + i) % 300)).await?;
        }
        env.open(&first).await?;
        if step("thread") {
            let root = env
                .read(|_, s, _| {
                    s.state()
                        .windows
                        .get(&ConversationId(Arc::from(first.as_str())))
                        .and_then(|w| w.messages().iter().rev().find(|m| m.reply_count > 0))
                        .map(|m| m.id.clone())
                })
                .flatten()
                .ok_or("no thread root in the first conversation")?;
            env.window
                .update(&mut env.cx, |root_view, window, cx| {
                    root_view.open_thread_panel(root, window, cx)
                })
                .map_err(|e| e.to_string())?;
            env.sleep(Duration::from_millis(500)).await;
            env.next_frame().await?;
        }
        if step("profile") {
            env.window
                .update(&mut env.cx, |root_view, window, cx| {
                    if let Some(s) = root_view.session().cloned() {
                        s.update(cx, |s, cx| {
                            s.show_profile(domain::UserId(Arc::from(member_id(3 + round))), cx)
                        });
                    }
                    root_view.open_profile_panel(window, cx);
                })
                .map_err(|e| e.to_string())?;
            env.sleep(Duration::from_millis(500)).await;
            env.next_frame().await?;
        }
        if step("search") {
            env.window
                .update(&mut env.cx, |root_view, window, cx| {
                    root_view.open_search(window, cx);
                    if let Some(p) = root_view.search_panel(cx).cloned() {
                        p.update(cx, |p, cx| p.set_query("deploy", cx));
                    }
                })
                .map_err(|e| e.to_string())?;
            env.sleep(Duration::from_secs(1)).await;
            env.next_frame().await?;
        }
        if step("popout") {
            let ws = env
                .read(|_, s, _| s.state().workspace.clone())
                .ok_or("no session")?;
            let pop = ConversationId(Arc::from(conversation_id(1).as_str()));
            env.cx
                .update(|cx| crate::popout::open_conversation(ws, pop, cx));
            env.sleep(Duration::from_secs(2)).await;
        }
        env.window
            .update(&mut env.cx, |root_view, _, cx| {
                root_view.perf_close_right(cx)
            })
            .map_err(|e| e.to_string())?;
        env.cx.update(|cx| crate::popout::close_all(cx, false));
        env.open(&first).await?;
        after.push(env.mark(opts, &format!("closed{}", round + 1)).await?);
    }
    let (one, last) = (after[0], after[after.len() - 1]);
    Ok(report(
        opts,
        "browse",
        0.0,
        &[
            ("mem_mb", last.mem_mb),
            ("mem_start_mb", start.mem_mb),
            ("mem_growth_mb", last.mem_mb - start.mem_mb),
            (
                "mem_per_round_mb",
                (last.mem_mb - one.mem_mb) / (after.len() - 1).max(1) as f64,
            ),
            ("heap_start_mb", start.heap_mb),
            ("heap_growth_mb", last.heap_mb - start.heap_mb),
            (
                "heap_per_round_mb",
                (last.heap_mb - one.heap_mb) / (after.len() - 1).max(1) as f64,
            ),
            ("images_mb", last.images_mb),
            ("windows", last.windows as f64),
            ("threads", last.threads as f64),
            ("ns_windows", last.ns_windows as f64),
        ],
    ))
}

/// Closing a window: opens a conversation pop-out, closes it and reads the
/// footprint `CLOSED_AFTER` later, with no input in between, so what an idle
/// app keeps of a closed window shows. `CLOSE_ROUNDS` times; reports the last.
async fn close(env: &mut Env, opts: &Options) -> Result<Report, String> {
    const CLOSE_ROUNDS: usize = 3;
    const CLOSED_AFTER: Duration = Duration::from_secs(2);
    env.open(&conversation_id(0)).await?;
    env.sleep(Duration::from_secs(3)).await;
    let memory = || sample().map(|s| s.memory_mb).ok_or("no process sampler");
    let (mut open_mb, mut closed_mb, mut windows) = (0.0, 0.0, 0);
    for round in 0..CLOSE_ROUNDS {
        let ws = env
            .read(|_, s, _| s.state().workspace.clone())
            .ok_or("no session")?;
        let pop = ConversationId(Arc::from(conversation_id(1).as_str()));
        env.cx
            .update(|cx| crate::popout::open_conversation(ws, pop, cx));
        env.sleep(Duration::from_secs(2)).await;
        open_mb = memory()?;
        env.cx.update(|cx| crate::popout::close_all(cx, false));
        env.sleep(CLOSED_AFTER).await;
        closed_mb = memory()?;
        windows = ns_windows();
        eprintln!(
            "close {round}: open {open_mb:.1} MB, closed {closed_mb:.1} MB, {windows} windows"
        );
    }
    Ok(report(
        opts,
        "close",
        0.0,
        &[
            ("mem_mb", closed_mb),
            ("mem_open_mb", open_mb),
            ("mem_returned_mb", open_mb - closed_mb),
            ("ns_windows", windows as f64),
        ],
    ))
}

async fn start(env: &mut Env, opts: &Options) -> Result<Report, String> {
    let t0 = process_start();
    let paint = crate::perf::first_frame()
        .map(|t| t.duration_since(t0).as_secs_f64() * 1e3)
        .ok_or("no frame drawn yet")?;
    env.wait_for("cached content", |e| {
        e.read(|_, s, _| s.state().windows.values().any(|w| !w.messages().is_empty()))
            .unwrap_or(false)
    })
    .await?;
    let content = env
        .next_frame()
        .await
        .map(|f| f.presented.at.duration_since(t0).as_secs_f64() * 1e3)?;
    let b = sample().ok_or("no process sampler on this OS")?;
    Ok(report(
        opts,
        &opts.scenario,
        content / 1e3,
        &[
            ("mem_mb", b.memory_mb),
            ("paint_ms", paint),
            ("content_ms", content),
        ],
    ))
}

async fn warm(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    env.sleep(Duration::from_secs(3)).await;
    Ok(report(opts, "warm", 3.0, &[]))
}

async fn soak(env: &mut Env, opts: &Options) -> Result<Report, String> {
    env.open(&conversation_id(0)).await?;
    let total = (opts.hours * 3600.0) as u64;
    let mark_at = total.min(3600).max(total / 8);
    let mut mark = 0.0;
    let t0 = Instant::now();
    for sec in 0..total {
        if sec % 120 == 0 {
            env.open(&conversation_id(((sec / 120) % 8) as usize))
                .await?;
        }
        let shown = conversation_id(((sec / 120) % 8) as usize);
        env.provider.push_event(posted(&shown, sec).0);
        env.sleep(Duration::from_secs(1)).await;
        if sec == mark_at {
            mark = sample().ok_or("sampler")?.memory_mb;
        }
    }
    env.sleep(Duration::from_secs(600)).await;
    let b = sample().ok_or("no process sampler on this OS")?;
    Ok(report(
        opts,
        "soak",
        t0.elapsed().as_secs_f64(),
        &[
            ("mem_mb", b.memory_mb),
            ("mem_drift_mb", b.memory_mb - mark),
        ],
    ))
}

/// What each pane after the first adds, from the footprint with one pane and
/// with `panes`.
fn per_extra_pane_mb(one_mb: f64, many_mb: f64, panes: usize) -> f64 {
    (many_mb - one_mb) / (panes - 1) as f64
}

/// Runs the scenario once the window exists, writes the report and quits.
pub fn spawn(opts: Options, window: Window, provider: Arc<FakeProvider>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let mut env = Env::new(window, provider, cx.clone());
        // `PARLA_PERF_DRAW_DELAY_MS`: a known cost in the draw, which the
        // latency figures have to show.
        if let Some(ms) = std::env::var("PARLA_PERF_DRAW_DELAY_MS")
            .ok()
            .and_then(|v| v.parse().ok())
        {
            set_draw_delay(Duration::from_millis(ms));
        }
        let result = async {
            env.ready().await?;
            match opts.scenario.as_str() {
                "idle" => idle(&mut env, &opts, false).await,
                "idle-hidden" => idle(&mut env, &opts, true).await,
                "emoji" => emoji(&mut env, &opts, false).await,
                "emoji-hidden" => emoji(&mut env, &opts, true).await,
                "scroll" => scroll(&mut env, &opts).await,
                "scroll-input" => scroll_input(&mut env, &opts).await,
                "hover-sweep" => hover_sweep(&mut env, &opts).await,
                "split4" => split4(&mut env, &opts).await,
                "type" => typing(&mut env, &opts).await,
                "switch" => switch(&mut env, &opts).await,
                "browse" => browse(&mut env, &opts).await,
                "close" => close(&mut env, &opts).await,
                "call-video" => call_video(&mut env, &opts).await,
                "start" | "start-cold" => start(&mut env, &opts).await,
                "warm" => warm(&mut env, &opts).await,
                "soak" => soak(&mut env, &opts).await,
                other => Err(format!("unknown scenario {other}; one of {SCENARIOS:?}")),
            }
        }
        .await;
        let code = match result {
            Ok(r) => {
                if r.scenario != "warm" {
                    match r.write(&opts.out) {
                        Ok(p) => println!("{}: {:?} -> {}", r.scenario, r.metrics, p.display()),
                        Err(e) => eprintln!("cannot write the report: {e}"),
                    }
                }
                0
            }
            Err(e) => {
                eprintln!("perf scenario {} failed: {e}", opts.scenario);
                1
            }
        };
        cx.update(|cx| cx.quit());
        // `quit` returns before the event loop ends; leave with the right status.
        std::thread::sleep(Duration::from_millis(300));
        std::process::exit(code);
    })
    .detach();
}

/// The main display's refresh period in ms, `None` where the OS does not say.
#[cfg(target_os = "macos")]
fn refresh_ms() -> Option<f64> {
    let mtm = objc2_foundation::MainThreadMarker::new()?;
    let fps = objc2_app_kit::NSScreen::mainScreen(mtm)?.maximumFramesPerSecond();
    (fps > 0).then_some(1000.0 / fps as f64)
}

#[cfg(not(target_os = "macos"))]
fn refresh_ms() -> Option<f64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split4_is_a_scenario_with_a_memory_budget_per_extra_pane() {
        assert!(SCENARIOS.contains(&"split4"));
        let budget: toml::Table = include_str!("../../tests/perf_budget.toml")
            .parse()
            .expect("perf_budget.toml parses");
        assert!(
            budget["budgets"].get("mem.split").is_some(),
            "mem.split row"
        );
        assert!(
            budget["limits"].get("split4.mem_per_pane_mb").is_some(),
            "split4.mem_per_pane_mb limit"
        );
    }

    #[test]
    fn the_memory_of_an_extra_pane_is_a_third_of_what_three_add() {
        assert_eq!(per_extra_pane_mb(80.0, 95.0, 4), 5.0);
    }

    #[test]
    fn idle_reports_the_first_window_without_input() {
        assert_eq!(pick_idle_window(&[0]), 0);
        assert_eq!(pick_idle_window(&[2, 0, 0]), 1);
        assert_eq!(pick_idle_window(&[1, 3, 0]), 2);
    }

    #[test]
    fn idle_with_input_in_every_window_reports_the_least_disturbed() {
        assert_eq!(pick_idle_window(&[3, 1, 2]), 1);
        assert_eq!(pick_idle_window(&[2, 2]), 0);
    }

    #[test]
    fn idle_settles_only_without_input_and_frames() {
        assert!(idle_settled(0, 0));
        assert!(!idle_settled(1, 0), "input");
        assert!(
            !idle_settled(0, 13),
            "the caret still blinks after a focus change"
        );
    }

    #[test]
    fn idle_settle_outlasts_the_caret_blink() {
        let rate = components::caret::BlinkRate::DEFAULT;
        let cycle = rate.on + rate.off;
        let stop = cycle
            * components::caret::IDLE_STOP
                .as_nanos()
                .div_ceil(cycle.as_nanos()) as u32;
        assert_eq!(components::caret::frame(rate, stop).next, None);
        assert!(IDLE_SETTLE * (IDLE_SETTLE_TRIES as u32 - 1) > stop);
    }

    #[test]
    fn idle_measures_again_only_after_input() {
        assert!(!measure_idle_again(&[0], IDLE_ATTEMPTS));
        assert!(measure_idle_again(&[1], IDLE_ATTEMPTS));
        assert!(measure_idle_again(&[1, 4], IDLE_ATTEMPTS));
        assert!(!measure_idle_again(&[1, 4, 2], IDLE_ATTEMPTS));
        assert!(!measure_idle_again(&[1, 0], IDLE_ATTEMPTS));
    }
}
