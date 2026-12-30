//! The composer's clip recorder and its review card (boards ComposerExtras
//! "Clip recorder" and VideoClip): they take the place of the message box
//! while open. The state machine is [`crate::clip_recorder::step`]; this
//! drives it, runs its effects and draws it.

use std::path::PathBuf;

use futures::StreamExt as _;
use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, SharedString, Task, Window, div, prelude::*,
};
use themes::{ActiveTheme, metrics};

use super::{Composer, ComposerSource};
use crate::clip::{ClipController, ClipState, control_label, format_time};
use crate::clip_recorder::{
    ClipCapture, ClipRecorderBackend, ClipRequest, Level, MAX_CLIP_MS, RecordKind, RecordedClip,
    RecorderEffect, RecorderFailure, RecorderInput, RecorderState, WAVE_BARS, recorder_channel,
    step,
};
use crate::controls::{ButtonKind, button_frame, on_activate};
use crate::icon::{Icon, IconName};
use crate::text_input::TextInput;

/// The macOS privacy pane for the microphone.
#[cfg(target_os = "macos")]
const MIC_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
/// The macOS privacy pane for the camera.
#[cfg(target_os = "macos")]
const CAMERA_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera";
/// The macOS privacy pane for screen recording.
#[cfg(target_os = "macos")]
const SCREEN_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// The recorder's working state, owned by the composer.
pub(super) struct RecorderUi {
    pub(super) state: RecorderState,
    /// What the next (or running) capture records; kept between clips.
    kind: RecordKind,
    capture: Option<Box<dyn ClipCapture>>,
    /// The level and end listeners of the running capture; dropping them
    /// stops listening.
    tasks: Vec<Task<()>>,
    /// Bumped per capture, so a late event of a cancelled one is ignored.
    generation: u64,
    device: SharedString,
    /// The clock and the limit, built when the second changes.
    time: SharedString,
    time_second: Option<u64>,
    max: SharedString,
    caption: Option<Entity<TextInput>>,
    focus_caption: bool,
    player: Option<ClipController>,
}

impl Default for RecorderUi {
    fn default() -> Self {
        Self {
            state: RecorderState::Idle,
            kind: RecordKind::Audio,
            capture: None,
            tasks: Vec::new(),
            generation: 0,
            device: SharedString::default(),
            time: SharedString::default(),
            time_second: None,
            max: SharedString::default(),
            caption: None,
            focus_caption: false,
            player: None,
        }
    }
}

/// A file name for a new recording, unique in the upload folder.
fn clip_path(dir: &std::path::Path, kind: RecordKind) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let short = id.get(..8).unwrap_or_default();
    dir.join(format!("clip-{short}.{}", kind.extension()))
}

impl<S: ComposerSource + 'static> Composer<S> {
    /// Where the clip recorder is (closed when idle).
    pub fn recorder_state(&self) -> &RecorderState {
        &self.recorder.state
    }

    /// The review's caption field, while a recorded clip is in review.
    pub fn clip_caption(&self) -> Option<&Entity<TextInput>> {
        self.recorder.caption.as_ref()
    }

    /// The record button shows: a backend is installed, the provider takes
    /// files, and the composer is not editing a sent message.
    pub(super) fn record_button_shown(&self, cx: &App) -> bool {
        self.editing.is_none()
            && self.files_supported()
            && cx.has_global::<ClipRecorderBackend>()
            && self.session.read(cx).capabilities().files
    }

    /// The record button: opens the recorder and starts recording.
    pub fn open_recorder(&mut self, cx: &mut Context<Self>) {
        if !self.record_button_shown(cx) || self.recorder.state.is_open() {
            return;
        }
        self.close_gif_picker(cx);
        self.recorder_input(RecorderInput::Open, cx);
    }

    /// The segmented choice: record as `kind` instead. A running capture is
    /// dropped and a new one starts.
    pub fn choose_record_kind(&mut self, kind: RecordKind, cx: &mut Context<Self>) {
        let offered = cx
            .try_global::<ClipRecorderBackend>()
            .is_some_and(|b| b.0.kinds().contains(&kind));
        if !offered || kind == self.recorder.kind {
            return;
        }
        self.recorder.kind = kind;
        self.recorder_input(RecorderInput::Restart, cx);
    }

    /// Closes the recorder, dropping a recording or a clip in review.
    pub(super) fn discard_recorder(&mut self, cx: &mut Context<Self>) {
        if self.recorder.state.is_open() {
            self.recorder_input(RecorderInput::Discard, cx);
        }
    }

    /// Steps the recorder; the buttons and the capture's events come through
    /// here (and visual scenarios, to stage a state).
    pub fn recorder_input(&mut self, input: RecorderInput, cx: &mut Context<Self>) {
        let state = std::mem::replace(&mut self.recorder.state, RecorderState::Idle);
        let (next, effects) = step(state, input);
        self.recorder.state = next;
        for e in effects {
            self.recorder_effect(e, cx);
        }
        self.sync_review(cx);
        self.sync_time(cx);
        if !self.recorder.state.is_open() {
            self.refocus = true;
        }
        cx.notify();
    }

    fn recorder_effect(&mut self, effect: RecorderEffect, cx: &mut Context<Self>) {
        match effect {
            RecorderEffect::Start => self.start_capture(cx),
            RecorderEffect::Stop => {
                if let Some(c) = self.recorder.capture.as_mut() {
                    c.stop();
                }
            }
            RecorderEffect::Cancel => {
                if let Some(mut c) = self.recorder.capture.take() {
                    c.cancel();
                }
                self.recorder.tasks.clear();
            }
            RecorderEffect::Upload { clip, caption } => {
                self.recorder.capture = None;
                self.recorder.tasks.clear();
                let caption = caption
                    .then_some(self.recorder.caption.as_ref())
                    .flatten()
                    .map(|i| i.read(cx).text().trim().to_string())
                    .filter(|t| !t.is_empty());
                let (c, thread) = (self.conversation.clone(), self.thread_ts());
                self.session
                    .update(cx, |s, cx| s.send_clip(c, thread, clip, caption, cx));
            }
            // A take that will not be sent: the recorder made it.
            RecorderEffect::Delete(path) => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn start_capture(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = cx.try_global::<ClipRecorderBackend>().cloned() else {
            self.recorder.state = RecorderState::Failed(RecorderFailure::Unsupported);
            return;
        };
        // No uploads folder (the browser app): there is nowhere to record to.
        let Some(dir) = self.upload_dir.clone() else {
            self.recorder.state = RecorderState::Failed(RecorderFailure::Unsupported);
            return;
        };
        if std::fs::create_dir_all(&dir).is_err() {
            self.recorder.state = RecorderState::Failed(RecorderFailure::Write);
            return;
        }
        // The remembered kind may not exist here (another backend).
        if !backend.0.kinds().contains(&self.recorder.kind) {
            self.recorder.kind = backend.0.kinds().first().copied().unwrap_or_default();
        }
        self.recorder.device = match backend.0.device_name(cx) {
            Some(name) => name.into(),
            None => t!(cx, "clip-recorder-default-device").into_owned().into(),
        };
        self.recorder.max = t!(cx, "clip-recorder-max", time = format_time(MAX_CLIP_MS))
            .into_owned()
            .into();
        self.recorder.generation += 1;
        let generation = self.recorder.generation;
        let (events, rx) = recorder_channel();
        let request = ClipRequest {
            path: clip_path(&dir, self.recorder.kind),
            kind: self.recorder.kind,
        };
        self.recorder.capture = Some(backend.0.start(request, events, cx));
        let mut levels = rx.level;
        let done = rx.done;
        self.recorder.tasks = vec![
            cx.spawn(async move |this, cx| {
                while let Some(level) = levels.next().await {
                    if this
                        .update(cx, |c, cx| c.recorder_level(generation, level, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }),
            cx.spawn(async move |this, cx| {
                // A dropped sender (a backend that went away) reads as a
                // failed write.
                let result = done.await.unwrap_or(Err(RecorderFailure::Write));
                this.update(cx, |c, cx| c.recorder_finished(generation, result, cx))
                    .ok();
            }),
        ];
    }

    fn recorder_level(&mut self, generation: u64, level: Level, cx: &mut Context<Self>) {
        if generation == self.recorder.generation {
            self.recorder_input(RecorderInput::Level(level), cx);
        }
    }

    fn recorder_finished(
        &mut self,
        generation: u64,
        result: Result<RecordedClip, RecorderFailure>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.recorder.generation {
            return;
        }
        self.recorder.capture = None;
        self.recorder_input(RecorderInput::Finished(result), cx);
    }

    /// Builds the review's caption field and player when the review opens,
    /// drops them when it closes.
    fn sync_review(&mut self, cx: &mut Context<Self>) {
        match &self.recorder.state {
            RecorderState::Review(clip) => {
                if self.recorder.player.is_none() {
                    let name = clip
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let size = std::fs::metadata(&clip.path).map_or(0, |m| m.len());
                    self.recorder.player = Some(ClipController::local(
                        clip.path.clone(),
                        &name,
                        size,
                        Some(clip.duration_ms),
                        Box::new(crate::platform::new_player),
                    ));
                }
                if self.recorder.caption.is_none() {
                    let placeholder = t!(cx, "clip-review-caption").into_owned();
                    let input = cx.new(|cx| {
                        let mut i = TextInput::new(cx);
                        i.set_single_line(true);
                        i.set_placeholder_str(&placeholder);
                        i
                    });
                    self.recorder.caption = Some(input);
                    self.recorder.focus_caption = true;
                }
            }
            _ => {
                self.recorder.player = None;
                self.recorder.caption = None;
            }
        }
    }

    /// Rebuilds the clock text when the shown second changes.
    fn sync_time(&mut self, _cx: &mut Context<Self>) {
        let second = self.recorder.state.elapsed_ms().map(|ms| ms / 1000);
        if second != self.recorder.time_second {
            self.recorder.time_second = second;
            self.recorder.time = second
                .map(|s| format_time(s * 1000))
                .unwrap_or_default()
                .into();
        }
    }

    fn review_click(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.recorder.player.as_mut() {
            p.click();
        }
        cx.notify();
    }

    /// The recorder or review card in place of the message box, or `None`
    /// when the recorder is closed.
    pub(super) fn render_recorder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = match &self.recorder.state {
            RecorderState::Idle => return None,
            RecorderState::Review(clip) => {
                let (duration, kind) = (clip.duration_ms, clip.kind);
                self.render_review(duration, kind, window, cx)
            }
            RecorderState::Failed(why) => {
                let why = *why;
                self.render_failure(why, cx)
            }
            _ => self.render_recording(cx),
        };
        let colors = *cx.theme().colors();
        Some(
            div()
                .relative()
                .w_full()
                .px(metrics::SPACE_7)
                .pt(metrics::SPACE_2)
                .pb(metrics::SPACE_6)
                .when_some(self.outer_pad, |d, (t, r, b, l)| d.pt(t).pr(r).pb(b).pl(l))
                .bg(self.ground(&colors))
                .child(card)
                .into_any_element(),
        )
    }

    fn card_frame(colors: &themes::ThemeColors) -> gpui::Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .px(metrics::SPACE_6)
            .py(metrics::SPACE_5)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border_strong)
            .bg(colors.surface_background)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Sm))
    }

    fn render_recording(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let danger = theme.status().error;
        let finishing = matches!(self.recorder.state, RecorderState::Finishing { .. });
        let wave = self.recorder.state.wave();
        let filled = wave.map_or(0, |w| w.len());
        let bars = (0..WAVE_BARS).map(|i| {
            let peak = wave.and_then(|w| w.bars().nth(i));
            div()
                .flex_none()
                .w(metrics::LAYOUT_WAVE_BAR)
                .rounded(metrics::SPACE_1)
                .h(match peak {
                    Some(p) => (metrics::SPACE_10 * p).max(metrics::SPACE_2),
                    None => metrics::SPACE_2,
                })
                .bg(if i < filled {
                    tokens.signal
                } else {
                    colors.border_strong
                })
        });
        let dot = div()
            .debug_selector(|| "clip-recorder-dot".into())
            .flex_none()
            .size(metrics::LAYOUT_REC_DOT)
            .rounded(metrics::radius_full())
            .bg(danger)
            .shadow(vec![crate::controls::ring_band(
                tokens.danger_soft,
                metrics::SPACE_2,
                false,
            )]);
        let top = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_6)
            .child(dot)
            .child(
                div()
                    .debug_selector(|| "clip-recorder-time".into())
                    .flex_none()
                    .min_w(metrics::SPACE_11)
                    .font_family(self.code_font.clone())
                    .text_size(metrics::font_size_lg())
                    .font_weight(metrics::font_weight_medium())
                    .text_color(colors.text)
                    .child(self.recorder.time.clone()),
            )
            .child(
                div()
                    .id("clip-recorder-wave")
                    .debug_selector(|| "clip-recorder-wave".into())
                    .role(gpui::Role::Meter)
                    .aria_label(t!(cx, "clip-recorder-level").into_owned())
                    .flex_1()
                    .min_w_0()
                    .h(metrics::SPACE_10)
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_1)
                    .children(bars),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(themes::metrics::text_xs())
                    .text_color(tokens.text_subtle)
                    .child(self.recorder.max.clone()),
            );
        let kinds: Vec<RecordKind> = cx
            .try_global::<ClipRecorderBackend>()
            .map(|b| b.0.kinds().to_vec())
            .unwrap_or_default();
        let current = self.recorder.kind;
        let choice = kinds.len() > 1;
        // One kind is a plain label of what records; several are a choice.
        let segment = (!kinds.is_empty()).then(|| {
            div()
                .id("clip-recorder-kinds")
                .when(choice, |d| {
                    d.role(gpui::Role::RadioGroup)
                        .aria_label(t!(cx, "clip-recorder-kind").into_owned())
                })
                .flex()
                .flex_none()
                .p(metrics::SPACE_1)
                .rounded(metrics::radius_md())
                .bg(tokens.bg_sunken)
                .children(kinds.into_iter().map(|kind| {
                    let on = kind == current;
                    let label = kind_label(kind, cx);
                    let chip = div()
                        .id(kind_id(kind))
                        .debug_selector(move || {
                            if choice {
                                kind_id(kind)
                            } else {
                                "clip-recorder-audio"
                            }
                            .into()
                        })
                        .when(choice, |d| {
                            d.role(gpui::Role::RadioButton)
                                .aria_label(label.clone())
                                .aria_selected(on)
                        })
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .px(metrics::SPACE_4)
                        .py(metrics::SPACE_1)
                        .rounded(metrics::radius_sm())
                        .text_size(themes::metrics::text_xs())
                        .font_weight(metrics::font_weight_medium())
                        .when(choice, |d| {
                            d.cursor_pointer()
                                .tab_stop(true)
                                .focusable()
                                .focus_visible(crate::controls::focus_style(&colors))
                        })
                        .child(Icon::new(kind_icon(kind)).size(metrics::ICON_SIZE_SM))
                        .child(label);
                    let chip = if on {
                        chip.bg(colors.surface_background)
                            .shadow(crate::controls::shadow(crate::controls::Shadow::Sm))
                            .text_color(colors.text)
                    } else {
                        chip.text_color(tokens.text_subtle)
                            .hover(move |d| d.bg(colors.element_hover))
                    };
                    if choice {
                        on_activate(chip, cx, move |this, _, cx| {
                            this.choose_record_kind(kind, cx)
                        })
                        .into_any_element()
                    } else {
                        chip.into_any_element()
                    }
                }))
        });
        let device = div()
            .debug_selector(|| "clip-recorder-device".into())
            .flex()
            .items_center()
            .gap(metrics::SPACE_2)
            .min_w_0()
            .text_size(themes::metrics::text_xs())
            .text_color(tokens.text_subtle)
            .child(
                Icon::new(IconName::Mic)
                    .size(metrics::ICON_SIZE_SM)
                    .color(tokens.text_subtle),
            )
            .child(div().truncate().child(self.recorder.device.clone()));
        let discard = on_activate(
            small(
                "clip-recorder-discard",
                ButtonKind::Secondary,
                true,
                &colors,
            )
            .border_color(gpui::transparent_black())
            .bg(gpui::transparent_black())
            .text_color(danger)
            .hover(move |d| d.bg(colors.element_hover))
            .child(
                Icon::new(IconName::Trash)
                    .size(metrics::ICON_SIZE_SM)
                    .color(danger),
            )
            .child(t!(cx, "clip-recorder-discard").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Discard, cx),
        );
        let stop = on_activate(
            small(
                "clip-recorder-stop",
                ButtonKind::Secondary,
                !finishing,
                &colors,
            )
            .child(
                div()
                    .size(metrics::LAYOUT_REC_DOT)
                    .rounded(metrics::SPACE_1)
                    .bg(colors.text),
            )
            .child(t!(cx, "clip-recorder-stop").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Stop, cx),
        );
        let send = on_activate(
            small("clip-recorder-send", ButtonKind::Primary, true, &colors)
                .child(
                    Icon::new(IconName::Send)
                        .size(metrics::ICON_SIZE_SM)
                        .color(colors.text_on_accent),
                )
                .child(t!(cx, "clip-recorder-send").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::SendNow, cx),
        );
        Self::card_frame(&colors)
            .debug_selector(|| "clip-recorder".into())
            .child(top)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .mt(metrics::SPACE_5)
                    .pt(metrics::SPACE_5)
                    .border_t(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .children(segment)
                    .child(device)
                    .child(div().flex_1())
                    .child(discard)
                    .child(stop)
                    .child(send),
            )
    }

    fn render_failure(&mut self, why: RecorderFailure, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let colors = *theme.colors();
        let text = match why {
            RecorderFailure::Denied => t!(cx, "clip-recorder-error-denied"),
            RecorderFailure::CameraDenied => t!(cx, "clip-recorder-error-denied-camera"),
            RecorderFailure::ScreenDenied => t!(cx, "clip-recorder-error-denied-screen"),
            // The recorder closes on this; never drawn.
            RecorderFailure::Cancelled => t!(cx, "clip-recorder-error-write"),
            RecorderFailure::Device => t!(cx, "clip-recorder-error-device"),
            RecorderFailure::Write => t!(cx, "clip-recorder-error-write"),
            RecorderFailure::Unsupported => t!(cx, "clip-recorder-error-unsupported"),
        }
        .into_owned();
        #[cfg(target_os = "macos")]
        let settings = match why {
            RecorderFailure::Denied => Some(MIC_SETTINGS_URL),
            RecorderFailure::CameraDenied => Some(CAMERA_SETTINGS_URL),
            RecorderFailure::ScreenDenied => Some(SCREEN_SETTINGS_URL),
            _ => None,
        }
        .map(|url| {
            small(
                "clip-recorder-settings",
                ButtonKind::Secondary,
                true,
                &colors,
            )
            .child(t!(cx, "clip-recorder-open-settings").into_owned())
            .on_click(move |_, _, cx| cx.open_url(url))
        });
        #[cfg(not(target_os = "macos"))]
        let settings: Option<gpui::Stateful<gpui::Div>> = None;
        let close = on_activate(
            small("clip-recorder-close", ButtonKind::Secondary, true, &colors)
                .child(t!(cx, "clip-recorder-close").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Discard, cx),
        );
        Self::card_frame(&colors)
            .debug_selector(|| "clip-recorder".into())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .id("clip-recorder-error")
                            .debug_selector(|| "clip-recorder-error".into())
                            .role(gpui::Role::Alert)
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_3)
                            .flex_1()
                            .min_w_0()
                            .text_size(themes::metrics::text_sm())
                            .text_color(colors.text)
                            .child(
                                Icon::new(match why {
                                    RecorderFailure::CameraDenied
                                    | RecorderFailure::ScreenDenied => IconName::VideoOff,
                                    _ => IconName::MicOff,
                                })
                                .size(metrics::ICON_SIZE_MD)
                                .color(theme.status().error),
                            )
                            .child(div().flex_1().min_w_0().child(text)),
                    )
                    .children(settings)
                    .child(close),
            )
    }

    fn render_review(
        &mut self,
        duration_ms: u64,
        kind: RecordKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if std::mem::take(&mut self.recorder.focus_caption)
            && let Some(input) = &self.recorder.caption
        {
            let h = input.read(cx).focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&h, cx));
        }
        let l = i18n::gpui::localizer(cx);
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(theme);
        let (state, position) = match self.recorder.player.as_mut() {
            Some(p) => {
                p.tick();
                if p.wants_frame() {
                    window.request_animation_frame();
                }
                (p.state().clone(), p.position_ms())
            }
            None => (ClipState::Poster, 0),
        };
        let playing = state == ClipState::Playing;
        let chip_time = if matches!(state, ClipState::Playing | ClipState::Paused) {
            format_time(position)
        } else {
            format_time(duration_ms)
        };
        let thumb = on_activate(
            div()
                .id("clip-review-player")
                .debug_selector(|| "clip-review-player".into())
                .role(gpui::Role::Button)
                .aria_label(control_label(&state, &l))
                .relative()
                .flex_none()
                .w(metrics::LAYOUT_CLIP_THUMB_WIDTH)
                .h(metrics::LAYOUT_CLIP_THUMB_HEIGHT)
                .rounded(metrics::radius_floating())
                .overflow_hidden()
                .bg(tokens.viewer_bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(metrics::SPACE_9)
                        .rounded(metrics::radius_full())
                        .bg(tokens.viewer_text)
                        .child(
                            Icon::new(if playing {
                                IconName::Pause
                            } else {
                                IconName::Play
                            })
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.viewer_bg),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "clip-review-time".into())
                        .absolute()
                        .right(metrics::SPACE_4)
                        .bottom(metrics::SPACE_3)
                        .px(metrics::SPACE_3)
                        .rounded(metrics::radius_full())
                        .bg(tokens.viewer_nav_bg)
                        .text_color(tokens.viewer_text)
                        .text_size(metrics::font_size_2xs())
                        .font_weight(metrics::font_weight_semibold())
                        .child(chip_time),
                ),
            cx,
            |this, _, cx| this.review_click(cx),
        );
        let head = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .text_size(themes::metrics::text_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(colors.text)
                    .child(t!(cx, "clip-review-title").into_owned()),
            )
            .child(
                div()
                    .debug_selector(|| "clip-review-kind".into())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .px(metrics::SPACE_4)
                    .py(metrics::SPACE_1)
                    .rounded(metrics::radius_full())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .text_size(themes::metrics::text_xs())
                    .text_color(colors.text_muted)
                    .child(
                        Icon::new(kind_icon(kind))
                            .size(metrics::ICON_SIZE_SM)
                            .color(colors.text_muted),
                    )
                    .child(kind_label(kind, cx)),
            );
        let caption = self.recorder.caption.clone().map(|input| {
            div()
                .debug_selector(|| "clip-review-caption".into())
                .w_full()
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_3)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(tokens.border_control)
                .bg(colors.surface_background)
                .text_size(themes::metrics::text_sm())
                .child(input)
        });
        let retake = on_activate(
            small("clip-review-retake", ButtonKind::Secondary, true, &colors)
                .child(Icon::new(IconName::Refresh).size(metrics::ICON_SIZE_SM))
                .child(t!(cx, "clip-review-retake").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Retake, cx),
        );
        let discard = on_activate(
            small("clip-review-discard", ButtonKind::Secondary, true, &colors)
                .border_color(gpui::transparent_black())
                .bg(gpui::transparent_black())
                .hover(move |d| d.bg(colors.element_hover))
                .child(Icon::new(IconName::Trash).size(metrics::ICON_SIZE_SM))
                .child(t!(cx, "clip-recorder-discard").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Discard, cx),
        );
        let send = on_activate(
            small("clip-review-send", ButtonKind::Primary, true, &colors)
                .child(
                    Icon::new(IconName::Send)
                        .size(metrics::ICON_SIZE_SM)
                        .color(colors.text_on_accent),
                )
                .child(t!(cx, "clip-recorder-send").into_owned()),
            cx,
            |this, _, cx| this.recorder_input(RecorderInput::Send, cx),
        );
        Self::card_frame(&colors)
            .debug_selector(|| "clip-review".into())
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_6)
                    .child(thumb)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_4)
                            .child(head)
                            .children(caption)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(metrics::SPACE_4)
                                    .child(retake)
                                    .child(discard)
                                    .child(div().flex_1())
                                    .child(send),
                            ),
                    ),
            )
    }
}

/// A small button frame (board `btn-sm`) with an icon and a label.
fn small(
    id: &'static str,
    kind: ButtonKind,
    enabled: bool,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    button_frame(id, kind, enabled, colors)
        .debug_selector(move || id.into())
        .role(gpui::Role::Button)
        .flex_none()
        .gap(metrics::SPACE_2)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_0)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
}

fn kind_icon(kind: RecordKind) -> IconName {
    match kind {
        RecordKind::Audio => IconName::Mic,
        RecordKind::Camera => IconName::Video,
        RecordKind::Screen => IconName::Screen,
    }
}

fn kind_id(kind: RecordKind) -> &'static str {
    match kind {
        RecordKind::Audio => "clip-recorder-kind-audio",
        RecordKind::Camera => "clip-recorder-kind-camera",
        RecordKind::Screen => "clip-recorder-kind-screen",
    }
}

fn kind_label(kind: RecordKind, cx: &App) -> String {
    match kind {
        RecordKind::Audio => t!(cx, "clip-recorder-audio"),
        RecordKind::Camera => t!(cx, "clip-recorder-camera"),
        RecordKind::Screen => t!(cx, "clip-recorder-screen"),
    }
    .into_owned()
}
