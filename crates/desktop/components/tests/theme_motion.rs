//! A theme file's `motion.*` keys reach the animations, and reduced motion
//! still wins over them.

use std::time::Duration;

use components::caret::{BlinkRate, frame};
use components::motion::{enter, exit, pop, presence, still};
use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};
use gpui_base::PresencePhase;
use settings::{Settings, ThemeMode};
use themes::{ThemeRegistry, metrics};

/// A theme whose `base` is slower than the default and whose curves are linear.
fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let dir = tempfile::tempdir().unwrap();
        let file = r#"{ "name": "Move", "themes": [ { "name": "Move", "appearance": "dark",
            "style": {
                "motion.duration.fast": 60,
                "motion.duration.base": 240,
                "motion.easing.standard": [0, 0, 1, 1],
                "motion.easing.exit": [0, 0, 1, 1],
                "motion.easing.pop": [0, 0, 1, 1]
            } } ] }"#;
        std::fs::write(dir.path().join("move.json"), file).unwrap();
        themes::init_default(cx);
        let registry = ThemeRegistry::global(cx);
        assert!(themes::load_user_themes(&registry, dir.path()).is_empty());
        let mut settings = Settings::default();
        settings.theme.mode = ThemeMode::Dark;
        settings.theme.dark = "Move".into();
        themes::apply(cx, &settings);
        components::init(cx);
    });
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

#[gpui::test]
fn the_presets_follow_the_theme(cx: &mut TestAppContext) {
    init(cx);
    for (anim, duration) in [(enter(), ms(240)), (exit(), ms(60)), (pop(), ms(240))] {
        assert_eq!(anim.duration, duration);
        let linear = metrics::cubic_bezier([0.0, 0.0, 1.0, 1.0], 0.25);
        assert_eq!((anim.easing)(0.25), linear);
    }
}

struct Host {
    open: bool,
    phase: Option<PresencePhase>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sample = presence("panel", self.open, cx).sample(window, cx);
        self.phase = Some(sample.phase);
        let root = div().size_full();
        if !sample.should_render() {
            return root;
        }
        root.child(div().debug_selector(|| "panel".into()).size_10())
    }
}

/// Opens the panel and returns its phase right after, and 200 ms later (past
/// the default `base`, short of the theme's).
fn open(cx: &mut TestAppContext) -> (PresencePhase, PresencePhase) {
    let (host, vcx) = cx.add_window_view(|_, _| Host {
        open: false,
        phase: None,
    });
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        host.update(cx, |host, cx| {
            host.open = true;
            cx.notify();
        })
    });
    let phase = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        host.read_with(vcx, |h, _| h.phase.unwrap())
    };
    let first = phase(vcx);
    vcx.executor().advance_clock(ms(200));
    vcx.update(|w, _| w.refresh());
    (first, phase(vcx))
}

#[gpui::test]
fn a_panel_enters_over_the_themes_duration(cx: &mut TestAppContext) {
    init(cx);
    let (_, later) = open(cx);
    assert_eq!(later, PresencePhase::Entering);
}

#[gpui::test]
fn reduce_motion_wins_over_the_theme(cx: &mut TestAppContext) {
    init(cx);
    assert_eq!(enter().duration, ms(240), "the theme is applied");
    cx.update(|cx| cx.set_reduce_motion(true));
    assert!(cx.update(|cx| still(cx)));
    let (first, later) = open(cx);
    assert_eq!(
        (first, later),
        (PresencePhase::Present, PresencePhase::Present)
    );
}

/// Frames the caret draws in one blink cycle.
fn caret_frames() -> u32 {
    let rate = BlinkRate::DEFAULT;
    let (mut elapsed, mut frames) = (Duration::ZERO, 0);
    while elapsed < rate.on + rate.off {
        elapsed += frame(rate, elapsed).next.unwrap();
        frames += 1;
    }
    frames
}

/// A fade is a fixed number of steps, so `fast` sets how long it takes and
/// never how many frames the loop draws.
#[gpui::test]
fn no_theme_makes_the_caret_draw_more_frames(cx: &mut TestAppContext) {
    let default = caret_frames();
    init(cx);
    assert_eq!(metrics::duration_fast(), ms(60), "the theme is applied");
    assert_eq!(caret_frames(), default);
}
