//! The Calls page of the Settings window (the SettingsCalls board): ringing
//! and its ringtone, how Parla joins a live_call and mute on join, and the
//! microphone, speaker and camera of native calls. Every key is read when a
//! ring or a join happens, so a change applies to the next one; a microphone
//! or speaker change also applies to the running call at once, a camera
//! change when the camera next starts. Beside the page, the camera preview;
//! under the microphone, its input level test (`device_tests`).

use components::a11y::Named as _;
use components::icon::IconName;
use components::settings_controls::{
    searchable_select, segment_icon, segmented, select_trigger_with, settings_row, switch,
};
use gpui::{Context, Window, div, prelude::*};
use settings::JoinWith;
use themes::{ActiveTheme as _, metrics};

use super::device_tests::{CameraPreview, MicMeter, TestState};
use super::sound_picker::Picker;
use super::{SettingChange, SettingsView, json_text, owned};

/// Builds the settings change for a chosen device.
type DeviceChange = fn(Option<String>) -> CallsChange;

/// The default ringtone, and "none" (the banner only).
pub const RINGTONE_CHIME: &str = sounds::DEFAULT_RINGTONE;
pub const RINGTONE_NONE: &str = sounds::NONE;

/// One edit a Calls page control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum CallsChange {
    Ring(bool),
    Ringtone(String),
    JoinWith(JoinWith),
    MuteOnJoin(bool),
    /// `None` follows the system default.
    InputDevice(Option<String>),
    OutputDevice(Option<String>),
    Camera(Option<String>),
    /// Linux: video through Cisco's OpenH264.
    OpenH264(bool),
    /// macOS: the Dock icon of a running call.
    DockIcon(bool),
}

/// Which device select is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceSide {
    Input,
    Output,
    Camera,
}

impl CallsChange {
    pub fn key_path(&self) -> Vec<String> {
        owned(match self {
            Self::Ring(_) => &["calls", "ring"],
            Self::Ringtone(_) => &["calls", "ringtone"],
            Self::JoinWith(_) => &["calls", "join_with"],
            Self::MuteOnJoin(_) => &["calls", "mute_on_join"],
            Self::InputDevice(_) => &["calls", "input_device"],
            Self::OutputDevice(_) => &["calls", "output_device"],
            Self::Camera(_) => &["calls", "camera"],
            Self::OpenH264(_) => &["calls", "openh264"],
            Self::DockIcon(_) => &["calls", "dock_icon"],
        })
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::Ring(v) | Self::MuteOnJoin(v) | Self::OpenH264(v) | Self::DockIcon(v) => {
                json_text(v)
            }
            Self::Ringtone(v) => json_text(v),
            Self::JoinWith(v) => json_text(v),
            Self::InputDevice(v) | Self::OutputDevice(v) | Self::Camera(v) => json_text(v),
        }
    }
}

impl SettingChange for CallsChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        CallsChange::raw_json(self)
    }
}

impl SettingsView {
    /// Plays ringtone `id` once for a preview, first stopping the one still
    /// playing; leaving the page stops it too.
    pub(super) fn play_ringtone_once(
        &mut self,
        id: &str,
        output: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.stop_ringtone_preview();
        self.ringtone_stop = super::host(cx).play_ringtone(id, output);
    }

    pub(super) fn stop_ringtone_preview(&mut self) {
        if let Some(stop) = self.ringtone_stop.take() {
            stop();
        }
    }

    pub(super) fn calls_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let calls = self.settings(cx).calls;

        let ring = self.wire(
            switch(
                "settings-calls-ring",
                calls.ring,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-calls-ring").into_owned(),
                calls.ring,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).calls.ring;
                v.apply(CallsChange::Ring(on), cx)
            },
        );
        let tones = self.sound_grid(
            Picker {
                sounds: sounds::ringtones(),
                current: calls.ringtone.clone(),
                default: sounds::DEFAULT_RINGTONE,
                select: "settings-calls-ringtone",
                play: "settings-calls-ringtone-play",
                none_label: t!(l, "settings-calls-ringtone-none").into_owned(),
            },
            l,
            cx,
            |v, id, cx| v.apply(CallsChange::Ringtone(id.into()), cx),
            |v, id, cx| {
                let output = v.settings(cx).calls.output_device;
                v.play_ringtone_once(id, output.as_deref(), cx)
            },
        );
        let ringing_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-calls-ring").into_owned(),
                None,
                ring,
                &colors,
                subtle,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .text_color(colors.text)
                            .child(t!(l, "settings-calls-ringtone").into_owned()),
                    )
                    .child(tones),
            );

        let join = |this: &Self,
                    cx: &mut Context<Self>,
                    id: &'static str,
                    icon: IconName,
                    label: String,
                    value: JoinWith| {
            let on = calls.join_with == value;
            let el = segment_icon(id, icon, label.clone(), on, &colors)
                .when(this.a11y, |el| el.a11y_radio(true, || label, on));
            this.wire(el, cx, move |v, _, cx| {
                v.apply(CallsChange::JoinWith(value), cx)
            })
        };
        let join_with = segmented(
            [
                join(
                    self,
                    cx,
                    "settings-calls-join-native",
                    IconName::Phone,
                    t!(l, "settings-calls-join-native").into_owned(),
                    JoinWith::Native,
                ),
                join(
                    self,
                    cx,
                    "settings-calls-join-window",
                    IconName::Monitor,
                    t!(l, "settings-calls-join-window").into_owned(),
                    JoinWith::Window,
                ),
                join(
                    self,
                    cx,
                    "settings-calls-join-browser",
                    IconName::Globe,
                    t!(l, "settings-calls-join-browser").into_owned(),
                    JoinWith::Browser,
                ),
                join(
                    self,
                    cx,
                    "settings-calls-join-provider",
                    IconName::External,
                    t!(l, "settings-calls-join-provider").into_owned(),
                    JoinWith::ProviderApp,
                ),
            ],
            &colors,
        )
        .self_start();
        let mute = self.wire(
            switch(
                "settings-calls-mute",
                calls.mute_on_join,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-calls-mute").into_owned(),
                calls.mute_on_join,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).calls.mute_on_join;
                v.apply(CallsChange::MuteOnJoin(on), cx)
            },
        );
        let dock_icon = cfg!(target_os = "macos").then(|| {
            let toggle = self.wire(
                switch(
                    "settings-calls-dock-icon",
                    calls.dock_icon,
                    &colors,
                    themes::parla_tokens(cx.theme()).switch_thumb,
                )
                .a11y_switch(
                    self.a11y,
                    || t!(l, "settings-calls-dock-icon").into_owned(),
                    calls.dock_icon,
                ),
                cx,
                |v, _, cx| {
                    let on = !v.settings(cx).calls.dock_icon;
                    v.apply(CallsChange::DockIcon(on), cx)
                },
            );
            settings_row(
                t!(l, "settings-calls-dock-icon").into_owned(),
                Some(t!(l, "settings-calls-dock-icon-help").into_owned().into()),
                toggle,
                &colors,
                subtle,
            )
        });
        let join_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(join_with)
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(t!(l, "settings-calls-join-help").into_owned()),
            )
            .child(settings_row(
                t!(l, "settings-calls-mute").into_owned(),
                None,
                mute,
                &colors,
                subtle,
            ))
            .children(dock_icon);

        let input =
            self.device_select(window, l, cx, DeviceSide::Input, calls.input_device.clone());
        let meter = self.mic_meter_entity(calls.input_device.clone(), cx);
        let preview = self.camera_preview_entity(cx);
        let camera = crate::device_check::device_check(cx)
            .has_camera()
            .then(|| self.device_select(window, l, cx, DeviceSide::Camera, calls.camera.clone()));
        let output = self.device_select(
            window,
            l,
            cx,
            DeviceSide::Output,
            calls.output_device.clone(),
        );
        let openh264 = cfg!(target_os = "linux").then(|| {
            let toggle = self.wire(
                switch(
                    "settings-calls-openh264",
                    calls.openh264,
                    &colors,
                    themes::parla_tokens(cx.theme()).switch_thumb,
                )
                .a11y_switch(
                    self.a11y,
                    || t!(l, "settings-calls-openh264").into_owned(),
                    calls.openh264,
                ),
                cx,
                |v, _, cx| {
                    let on = !v.settings(cx).calls.openh264;
                    v.apply(CallsChange::OpenH264(on), cx)
                },
            );
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_2)
                .child(settings_row(
                    t!(l, "settings-calls-openh264").into_owned(),
                    Some(t!(l, "settings-calls-openh264-help").into_owned().into()),
                    toggle,
                    &colors,
                    subtle,
                ))
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(subtle)
                        .child(t!(l, "settings-calls-openh264-notice").into_owned()),
                )
        });
        let devices_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-calls-input").into_owned(),
                None,
                input,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-calls-mic-test").into_owned(),
                Some(t!(l, "settings-calls-mic-test-help").into_owned().into()),
                meter,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-calls-output").into_owned(),
                None,
                output,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-calls-test-sound").into_owned(),
                Some(t!(l, "settings-calls-test-sound-help").into_owned().into()),
                self.wire(
                    components::controls::small_button_with_icon(
                        "settings-calls-test-sound",
                        IconName::Volume,
                        t!(l, "settings-calls-test-sound-play").into_owned(),
                        components::controls::ButtonKind::Secondary,
                        &colors,
                    )
                    .flex_none()
                    .when(self.a11y, |el| {
                        el.a11y_button(true, || {
                            t!(l, "settings-calls-test-sound-play").into_owned()
                        })
                    })
                    .debug_selector(|| "settings-calls-test-sound".into()),
                    cx,
                    // The chosen ringtone on the chosen speaker, once: it
                    // ends by itself.
                    |v, _, cx| {
                        let calls = v.settings(cx).calls;
                        let id = match sounds::find(&calls.ringtone) {
                            Some(s) if s.kind == sounds::Kind::Ringtone => s.id,
                            _ => sounds::DEFAULT_RINGTONE,
                        };
                        v.play_ringtone_once(id, calls.output_device.as_deref(), cx);
                    },
                ),
                &colors,
                subtle,
            ))
            .children(camera.map(|camera| {
                settings_row(
                    t!(l, "settings-calls-camera").into_owned(),
                    None,
                    camera,
                    &colors,
                    subtle,
                )
            }))
            .children(preview.map(|preview| {
                settings_row(
                    t!(l, "settings-calls-preview-title").into_owned(),
                    Some(t!(l, "settings-calls-preview-note").into_owned().into()),
                    preview,
                    &colors,
                    subtle,
                )
            }))
            .children(openh264);

        div()
            .flex()
            .flex_col()
            .child(Self::page_header(
                t!(l, "settings-calls-title").into_owned(),
                Some(t!(l, "settings-calls-subtitle").into_owned()),
                &colors,
            ))
            .child(div().h(metrics::SPACE_4))
            .child(Self::section(
                l,
                "settings-calls-ringing-title",
                "settings-calls-ringing-desc",
                ringing_body,
                true,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-calls-join-title",
                "settings-calls-join-desc",
                join_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-calls-devices-title",
                "settings-calls-devices-desc",
                devices_body,
                false,
                cx,
            ))
            .pb(metrics::SPACE_8)
    }

    /// A device select: closed it shows the choice (or the system default)
    /// without listing anything; opening it lists the connected devices off
    /// the main thread, once per open.
    fn device_select(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
        side: DeviceSide,
        chosen: Option<String>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        // The board leads each device select with its kind's icon.
        let (id, icon, change): (&'static str, IconName, DeviceChange) = match side {
            DeviceSide::Input => (
                "settings-calls-input",
                IconName::Mic,
                CallsChange::InputDevice,
            ),
            DeviceSide::Output => (
                "settings-calls-output",
                IconName::Headphones,
                CallsChange::OutputDevice,
            ),
            DeviceSide::Camera => (
                "settings-calls-camera",
                IconName::Video,
                CallsChange::Camera,
            ),
        };
        let default = t!(l, "settings-calls-device-default").into_owned();
        let open = self.device_open == Some(side);
        let shown = chosen.clone().unwrap_or_else(|| default.clone());
        let trigger = self.wire(
            select_trigger_with(id, Some(icon), shown.clone(), open, &colors).when(
                self.a11y,
                |el| {
                    let name = l.format("parla", id, None).into_owned();
                    el.a11y_select(true, || name, || shown.clone(), open)
                },
            ),
            cx,
            move |v, _, cx| v.toggle_device_select(side, cx),
        );
        // Row 0 is "System default"; the devices follow.
        let mut names = vec![gpui::SharedString::from(default)];
        // Always the full list, so a long one keeps its search state while
        // the select is closed.
        let devices = match side {
            DeviceSide::Input => &self.device_names.0,
            DeviceSide::Output => &self.device_names.1,
            DeviceSide::Camera => &self.camera_names,
        };
        names.extend(devices.iter().cloned().map(gpui::SharedString::from));
        let current = match chosen.as_deref() {
            None => Some(0),
            Some(c) => names.iter().position(|n| n.as_ref() == c),
        };
        let (pick, close) = (cx.entity(), cx.entity());
        let devices = names.clone();
        searchable_select(
            id,
            trigger,
            open,
            &names,
            current,
            |i| match i {
                0 => format!("{id}-default").into(),
                n => format!("{id}-{}", n - 1).into(),
            },
            &colors,
            move |i, _, cx| {
                let device = (i > 0).then(|| devices[i].to_string());
                pick.update(cx, |v, cx| v.apply(change(device), cx))
            },
            move |_, cx| {
                close.update(cx, |v, cx| {
                    v.device_open = None;
                    cx.notify();
                })
            },
            window,
            cx,
        )
    }

    /// Opens the microphone select as a click on it does (the visual
    /// scenario of an open select).
    pub fn open_input_select(&mut self, cx: &mut Context<Self>) {
        if self.device_open != Some(DeviceSide::Input) {
            self.toggle_device_select(DeviceSide::Input, cx);
        }
    }

    fn toggle_device_select(&mut self, side: DeviceSide, cx: &mut Context<Self>) {
        if self.device_open == Some(side) {
            self.device_open = None;
            cx.notify();
            return;
        }
        self.device_open = Some(side);
        if side == DeviceSide::Camera {
            let check = crate::device_check::device_check(cx);
            cx.spawn(async move |this, cx| {
                let names = cx.background_spawn(async move { check.cameras() }).await;
                this.update(cx, |v, cx| {
                    v.camera_names = names;
                    cx.notify();
                })
                .ok();
            })
            .detach();
            cx.notify();
            return;
        }
        let list = super::host(cx).device_lister(cx);
        cx.spawn(async move |this, cx| {
            let names = cx.background_spawn(async move { list() }).await;
            this.update(cx, |v, cx| {
                v.device_names = names;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl SettingsView {
    /// The microphone test, made on first show; it follows the chosen
    /// microphone (a running test restarts on a new one).
    fn mic_meter_entity(
        &mut self,
        microphone: Option<String>,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<MicMeter> {
        match &self.mic_meter {
            Some(m) => {
                m.update(cx, |m, cx| m.set_microphone(microphone, cx));
                m.clone()
            }
            None => {
                let m = cx.new(|cx| MicMeter::new(microphone, cx));
                self.mic_meter = Some(m.clone());
                m
            }
        }
    }

    /// The camera preview, where a camera can be captured; it follows the
    /// chosen camera.
    fn camera_preview_entity(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Entity<CameraPreview>> {
        if !crate::device_check::device_check(cx).has_camera() {
            return None;
        }
        let camera = self.settings(cx).calls.camera;
        let preview = match &self.camera_preview {
            Some(p) => {
                p.update(cx, |p, cx| p.set_camera(camera, cx));
                p.clone()
            }
            None => {
                let p = cx.new(|cx| CameraPreview::new(camera, cx));
                self.camera_preview = Some(p.clone());
                p
            }
        };
        Some(preview)
    }

    /// Stops the camera preview and the microphone test (the page is left).
    pub(super) fn stop_device_tests(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.camera_preview {
            p.update(cx, |p, cx| p.stop(cx));
        }
        if let Some(m) = &self.mic_meter {
            m.update(cx, |m, cx| m.stop(cx));
        }
    }

    /// Where the camera preview is.
    pub fn camera_preview_state(&self, cx: &gpui::App) -> TestState {
        self.camera_preview
            .as_ref()
            .map_or(TestState::Off, |p| p.read(cx).state())
    }

    /// Where the microphone test is.
    pub fn microphone_test_state(&self, cx: &gpui::App) -> TestState {
        self.mic_meter
            .as_ref()
            .map_or(TestState::Off, |m| m.read(cx).state())
    }

    /// The microphone test's last level, 0 to 1.
    pub fn microphone_level(&self, cx: &gpui::App) -> f32 {
        self.mic_meter.as_ref().map_or(0.0, |m| m.read(cx).level())
    }

    /// Presses Turn on preview (the visual scenarios).
    pub fn start_camera_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.camera_preview_entity(cx) {
            p.update(cx, |p, cx| p.start(cx));
        }
    }

    /// Presses Test microphone (the visual scenarios).
    pub fn start_microphone_test(&mut self, cx: &mut Context<Self>) {
        let microphone = self.settings(cx).calls.input_device;
        let m = self.mic_meter_entity(microphone, cx);
        m.update(cx, |m, cx| m.start(cx));
    }
}
