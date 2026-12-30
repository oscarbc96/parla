//! The Calls page's device checks (board SettingsCalls): the camera preview
//! and the microphone's input level meter. Each is its own
//! entity, so a frame or a level repaints it alone, never the page.
//!
//! Both start only on a press and stop on Stop, when the page is left
//! ([`SettingsView::stop_device_tests`]) and when the window closes (the
//! entity's release). Nothing polls: the preview repaints when a frame
//! arrives in its slot, the meter when the microphone reports a level. What
//! holds the device is dropped off the main thread (stopping may wait for a
//! thread).

use components::a11y::Named as _;
use std::sync::Arc;

use calls::frames::{FramePixels, TileKey, VideoFrame, VideoFrames};
use components::controls::{ButtonKind, on_activate_app, small_button_with_icon};
use components::icon::{Icon, IconName};
use components::{LivePicture, VideoPicture};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use gpui::{
    App, Context, IntoElement, ObjectFit, Render, RenderImage, Task, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics};

use crate::device_check::{CheckEnd, device_check};

/// The macOS privacy panes for the camera and the microphone.
const CAMERA_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera";
const MIC_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";

/// Bars in the input level meter (the board's eight).
pub const METER_BARS: usize = 8;
/// Bars from this one on are drawn hot (close to clipping).
const METER_HOT: usize = 6;
/// Levels that may wait for the page; more are dropped.
const LEVEL_QUEUE: usize = 8;

/// Where a camera preview or a microphone test is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TestState {
    #[default]
    Off,
    /// Asking for access and opening the device.
    Starting,
    On,
    /// The system refused access: System Settings changes it.
    Denied,
    /// The device failed or is missing.
    Failed,
}

impl TestState {
    fn running(self) -> bool {
        matches!(self, Self::Starting | Self::On)
    }

    fn ended(end: CheckEnd) -> Self {
        match end {
            CheckEnd::Denied => Self::Denied,
            CheckEnd::Failed => Self::Failed,
            CheckEnd::Done => Self::Off,
        }
    }
}

/// Drops what holds a device off the main thread.
fn release(running: Option<Box<dyn Send>>, cx: &App) {
    if let Some(r) = running {
        cx.background_spawn(async move { drop(r) }).detach();
    }
}

fn open_settings_button(
    id: &'static str,
    url: &'static str,
    label: String,
    colors: &themes::ThemeColors,
    a11y: bool,
) -> gpui::Stateful<gpui::Div> {
    on_activate_app(
        small_button_with_icon(
            id,
            IconName::External,
            label.clone(),
            ButtonKind::Secondary,
            colors,
        )
        .a11y_button(a11y, || label)
        .flex_none()
        .debug_selector(move || id.into()),
        move |_, cx| cx.open_url(url),
    )
}

/// A received or captured frame as the window paints it, moved: no copy.
pub fn video_picture(frame: VideoFrame) -> Option<VideoPicture> {
    match frame.pixels {
        FramePixels::Bgra(bgra) => VideoPicture::bgra(frame.width, frame.height, bgra),
        #[cfg(target_os = "macos")]
        FramePixels::Surface(surface) => Some(VideoPicture::Surface(surface.into_buffer())),
    }
}

/// The camera preview beside the Calls page.
pub struct CameraPreview {
    state: TestState,
    camera: Option<String>,
    running: Option<Box<dyn Send>>,
    picture: Option<LivePicture>,
    /// The painted image replaced since the last paint, to drop from the atlas.
    retired: Vec<Arc<RenderImage>>,
    tasks: Vec<Task<()>>,
}

impl CameraPreview {
    pub fn new(camera: Option<String>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|p, cx| {
            release(p.running.take(), cx);
            let last = p.picture.take().and_then(LivePicture::retire);
            for image in p.retired.drain(..).chain(last) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            state: TestState::Off,
            camera,
            running: None,
            picture: None,
            retired: Vec::new(),
            tasks: Vec::new(),
        }
    }

    pub fn state(&self) -> TestState {
        self.state
    }

    /// Uses `camera` from now on; a running preview restarts on it.
    pub fn set_camera(&mut self, camera: Option<String>, cx: &mut Context<Self>) {
        if self.camera == camera {
            return;
        }
        self.camera = camera;
        if self.state.running() {
            self.start(cx);
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.state.running() {
            self.stop(cx);
        } else {
            self.start(cx);
        }
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.halt(cx);
        let frames = Arc::new(VideoFrames::default());
        let own = TileKey::own();
        frames.set_visible(&own, true);
        let mut wake = frames.subscribe();
        let (end_tx, end_rx) = oneshot::channel();
        self.running = Some(device_check(cx).preview(
            self.camera.clone(),
            frames.clone(),
            Box::new(move |end| {
                let _ = end_tx.send(end);
            }),
        ));
        self.state = TestState::Starting;
        self.tasks = vec![
            cx.spawn(async move |this, cx| {
                while wake.next().await.is_some() {
                    frames.begin_read();
                    let Some(frame) = frames.take(&own) else {
                        continue;
                    };
                    let picture = video_picture(frame);
                    if this.update(cx, |p, cx| p.show(picture, cx)).is_err() {
                        break;
                    }
                }
            }),
            cx.spawn(async move |this, cx| {
                if let Ok(end) = end_rx.await {
                    this.update(cx, |p, cx| p.ended(end, cx)).ok();
                }
            }),
        ];
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.state == TestState::Off && self.running.is_none() {
            return;
        }
        self.halt(cx);
        self.state = TestState::Off;
        cx.notify();
    }

    /// Stops the device and the listeners and drops the frame.
    fn halt(&mut self, cx: &mut Context<Self>) {
        self.tasks.clear();
        release(self.running.take(), cx);
        let last = self.picture.take().and_then(LivePicture::retire);
        self.retired.extend(last);
    }

    fn show(&mut self, picture: Option<VideoPicture>, cx: &mut Context<Self>) {
        let Some(picture) = picture else {
            return;
        };
        let old = self.picture.replace(picture.into());
        self.retired.extend(old.and_then(LivePicture::retire));
        self.state = TestState::On;
        cx.notify();
    }

    fn ended(&mut self, end: CheckEnd, cx: &mut Context<Self>) {
        self.halt(cx);
        self.state = TestState::ended(end);
        cx.notify();
    }
}

impl Render for CameraPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        let a11y = window.is_a11y_active();
        let l = i18n::gpui::localizer(cx);
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let subtle = tokens.text_subtle;
        let frame = match (&self.picture, self.state) {
            (Some(picture), TestState::On) => div()
                .debug_selector(|| "settings-calls-preview-frame".into())
                .size_full()
                .child(picture.paint().element(ObjectFit::Cover))
                .into_any_element(),
            (_, state) => {
                let (icon, color, key) = match state {
                    TestState::Denied => (
                        IconName::VideoOff,
                        status.error,
                        "settings-calls-preview-denied",
                    ),
                    TestState::Failed => (
                        IconName::VideoOff,
                        status.error,
                        "settings-calls-preview-failed",
                    ),
                    TestState::Starting | TestState::On => {
                        (IconName::Video, subtle, "settings-calls-preview-starting")
                    }
                    TestState::Off => (IconName::VideoOff, subtle, "settings-calls-preview-off"),
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(metrics::SPACE_4)
                    .px(metrics::SPACE_5)
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_XL).color(color))
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .text_center()
                            .child(l.format("parla", key, None).into_owned()),
                    )
                    .into_any_element()
            }
        };
        let running = self.state.running();
        let this = cx.entity();
        let toggle = on_activate_app(
            small_button_with_icon(
                "settings-calls-preview",
                if running {
                    IconName::VideoOff
                } else {
                    IconName::Video
                },
                if running {
                    t!(l, "settings-calls-preview-stop")
                } else {
                    t!(l, "settings-calls-preview-start")
                }
                .into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .when(a11y, |el| {
                let key = if running {
                    "settings-calls-preview-stop"
                } else {
                    "settings-calls-preview-start"
                };
                el.a11y_button(true, || l.format("parla", key, None).into_owned())
            })
            .flex_none()
            .debug_selector(|| "settings-calls-preview".into()),
            move |_, cx| this.update(cx, |p, cx| p.toggle(cx)),
        );
        let settings = (cfg!(target_os = "macos") && self.state == TestState::Denied).then(|| {
            open_settings_button(
                "settings-calls-camera-settings",
                CAMERA_SETTINGS_URL,
                t!(l, "settings-calls-open-system-settings").into_owned(),
                &colors,
                a11y,
            )
        });
        div()
            .id("settings-calls-preview-box")
            .debug_selector(|| "settings-calls-preview-box".into())
            .role(gpui::Role::Group)
            .aria_label(t!(l, "settings-calls-preview-title").into_owned())
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_SETTINGS_PREVIEW)
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .h(metrics::LAYOUT_VIDEO_TILE)
                    .w_full()
                    .overflow_hidden()
                    .rounded(metrics::radius_lg())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(tokens.bg_sunken)
                    .child(frame),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(metrics::SPACE_3)
                    .child(toggle)
                    .children(settings),
            )
    }
}

/// The microphone test: a level meter and its Test / Stop button.
pub struct MicMeter {
    state: TestState,
    microphone: Option<String>,
    level: f32,
    running: Option<Box<dyn Send>>,
    tasks: Vec<Task<()>>,
}

impl MicMeter {
    pub fn new(microphone: Option<String>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|m, cx| release(m.running.take(), cx))
            .detach();
        Self {
            state: TestState::Off,
            microphone,
            level: 0.0,
            running: None,
            tasks: Vec::new(),
        }
    }

    pub fn state(&self) -> TestState {
        self.state
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    /// Uses `microphone` from now on; a running test restarts on it.
    pub fn set_microphone(&mut self, microphone: Option<String>, cx: &mut Context<Self>) {
        if self.microphone == microphone {
            return;
        }
        self.microphone = microphone;
        if self.state.running() {
            self.start(cx);
        }
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.state.running() {
            self.stop(cx);
        } else {
            self.start(cx);
        }
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.halt(cx);
        let (mut level_tx, mut levels) = mpsc::channel(LEVEL_QUEUE);
        let (end_tx, end_rx) = oneshot::channel();
        self.running = Some(device_check(cx).level(
            self.microphone.clone(),
            Box::new(move |l| {
                let _ = level_tx.try_send(l);
            }),
            Box::new(move |end| {
                let _ = end_tx.send(end);
            }),
        ));
        self.state = TestState::Starting;
        self.tasks = vec![
            cx.spawn(async move |this, cx| {
                while let Some(l) = levels.next().await {
                    let shown = this.update(cx, |m, cx| {
                        m.level = l.clamp(0.0, 1.0);
                        m.state = TestState::On;
                        cx.notify();
                    });
                    if shown.is_err() {
                        break;
                    }
                }
            }),
            cx.spawn(async move |this, cx| {
                if let Ok(end) = end_rx.await {
                    this.update(cx, |m, cx| {
                        m.halt(cx);
                        m.state = TestState::ended(end);
                        cx.notify();
                    })
                    .ok();
                }
            }),
        ];
        cx.notify();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.state == TestState::Off && self.running.is_none() {
            return;
        }
        self.halt(cx);
        self.state = TestState::Off;
        cx.notify();
    }

    fn halt(&mut self, cx: &mut Context<Self>) {
        self.tasks.clear();
        release(self.running.take(), cx);
        self.level = 0.0;
    }
}

/// Bars lit for `level` (0 to 1).
pub fn lit_bars(level: f32) -> usize {
    ((level.clamp(0.0, 1.0) * METER_BARS as f32).round() as usize).min(METER_BARS)
}

impl Render for MicMeter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let a11y = window.is_a11y_active();
        let l = i18n::gpui::localizer(cx);
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let running = self.state.running();
        let this = cx.entity();
        let toggle = on_activate_app(
            small_button_with_icon(
                "settings-calls-mic-test",
                if running {
                    IconName::MicOff
                } else {
                    IconName::Mic
                },
                if running {
                    t!(l, "settings-calls-mic-test-stop")
                } else {
                    t!(l, "settings-calls-mic-test-start")
                }
                .into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .when(a11y, |el| {
                let key = if running {
                    "settings-calls-mic-test-stop"
                } else {
                    "settings-calls-mic-test-start"
                };
                el.a11y_button(true, || l.format("parla", key, None).into_owned())
            })
            .flex_none()
            .debug_selector(|| "settings-calls-mic-test".into()),
            move |_, cx| this.update(cx, |m, cx| m.toggle(cx)),
        );
        let status_line = match self.state {
            TestState::Denied => Some(t!(l, "settings-calls-mic-denied")),
            TestState::Failed => Some(t!(l, "settings-calls-mic-failed")),
            _ => None,
        };
        let status_shown = status_line.is_some();
        let middle = match status_line {
            Some(text) => div()
                .id("settings-calls-mic-status")
                .role(gpui::Role::Alert)
                .text_size(metrics::font_size_xs())
                .text_color(status.error)
                .child(text.into_owned())
                .into_any_element(),
            None => {
                let lit = lit_bars(self.level);
                let bars = (0..METER_BARS).map(|i| {
                    let fill = if i >= lit {
                        tokens.border_control
                    } else if i >= METER_HOT {
                        status.warning
                    } else {
                        tokens.presence_active
                    };
                    div()
                        .flex_none()
                        .w(metrics::SPACE_3)
                        .h(metrics::ICON_SIZE_SM)
                        .rounded(metrics::SPACE_1)
                        .bg(fill)
                });
                div()
                    .id("settings-calls-mic-meter")
                    .debug_selector(|| "settings-calls-mic-meter".into())
                    .role(gpui::Role::Meter)
                    .aria_label(t!(l, "settings-calls-mic-level").into_owned())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_1)
                    .children(bars)
                    .into_any_element()
            }
        };
        let settings = (cfg!(target_os = "macos") && self.state == TestState::Denied).then(|| {
            open_settings_button(
                "settings-calls-mic-settings",
                MIC_SETTINGS_URL,
                t!(l, "settings-calls-open-system-settings").into_owned(),
                &colors,
                a11y,
            )
        });
        if status_shown {
            // The reason above its actions, so a narrow window does not
            // scatter them over three lines.
            return div()
                .flex()
                .flex_col()
                .items_end()
                .gap(metrics::SPACE_3)
                .child(middle)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(metrics::SPACE_3)
                        .children(settings)
                        .child(toggle),
                );
        }
        div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .child(middle)
            .child(toggle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_lights_bars_for_the_level() {
        assert_eq!(lit_bars(0.0), 0);
        assert_eq!(lit_bars(0.5), 4);
        assert_eq!(lit_bars(1.0), METER_BARS);
        assert_eq!(lit_bars(7.0), METER_BARS);
    }

    /// Draws the preview only while `drawn`, as [`CameraPreview`] in a window
    /// another app covers: no paint comes, the camera goes on.
    struct Covered {
        preview: gpui::Entity<CameraPreview>,
        drawn: bool,
    }

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().children(self.drawn.then(|| self.preview.clone()))
        }
    }

    #[gpui::test]
    fn a_covered_preview_holds_no_backlog_of_frames(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            themes::init_default(cx);
            components::init(cx);
        });
        let (host, vcx) = cx.add_window_view(|_, cx| Covered {
            preview: cx.new(|cx| CameraPreview::new(None, cx)),
            drawn: true,
        });
        let preview = host.read_with(vcx, |h, _| h.preview.clone());
        let show = |v: u8, vcx: &mut gpui::VisualTestContext| {
            preview.update(vcx, |p, cx| {
                p.show(VideoPicture::bgra(2, 2, vec![v; 16]), cx);
            });
            vcx.run_until_parked();
        };
        let cover = |drawn: bool, vcx: &mut gpui::VisualTestContext| {
            host.update(vcx, |h, cx| {
                h.drawn = drawn;
                cx.notify();
            });
            vcx.run_until_parked();
        };
        let newest = |p: &CameraPreview| {
            let picture = p.picture.as_ref().unwrap().picture().clone();
            picture.into_image().unwrap().as_bytes(0).unwrap()[0]
        };
        show(1, vcx);
        preview.read_with(vcx, |p, _| {
            assert!(p.picture.as_ref().unwrap().painted());
        });

        cover(false, vcx);
        for v in 0..50 {
            show(v, vcx);
        }
        preview.read_with(vcx, |p, _| {
            assert_eq!(p.retired.len(), 1, "only the painted frame waits");
            assert!(!p.picture.as_ref().unwrap().painted());
        });

        cover(true, vcx);
        preview.read_with(vcx, |p, _| {
            assert_eq!(newest(p), 49, "the newest frame shows at once");
            assert!(p.picture.as_ref().unwrap().painted());
            assert_eq!(p.retired.len(), 0);
        });
    }
}
