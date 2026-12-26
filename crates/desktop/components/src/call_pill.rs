//! The running call's pill (board CallTopPill): a live dot, the time since the
//! call started and who is in it, then Mute and Leave. A press on the pill
//! opens a panel under it with the people, the rest of the controls and a
//! full-width Leave. Nothing else of a call is drawn in the main window: its
//! video lives in the call window and the mini window.
//!
//! [`CALL_PILL_PLACE`] is the one place that says where the pill sits: the
//! title bar where Parla draws one, else the right end of the centre pane's
//! header row.
//!
//! Like [`crate::CallBar`] it is a plain view over a [`CallBarModel`], emits
//! [`CallBarEvent`] and repaints on a model change or, while the call is live,
//! at most once a second through a one-shot timer.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, FontFeatureTag, FontFeatures,
    Global, IntoElement, KeyDownEvent, MouseButton, Render, ScrollHandle, SharedString, Task,
    WeakEntity, Window, WindowId, div, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials_shared;
use crate::call_bar::{
    CallBarEvent, CallBarLayout, CallBarModel, CallBarPhase, CallPerson, DeviceMenuView,
    DevicePanel, DeviceRow, MuteControl, VideoButton, call_bar_layout, call_mark_ground,
    danger_hover, danger_soft_hover, device_row, muted_ground, speaking_ring, until_next_second,
};
use crate::call_card::live_pill;
use crate::controls::{floating, focus_style, on_activate};
use crate::icon::{Icon, IconName};
use crate::message_row::avatar_decorative;
use crate::reactions::tooltip_shared;

/// Most avatars the pill shows before "+N".
const MAX_PILL_AVATARS: usize = 3;

/// Rows of people the panel shows before it scrolls.
const PANEL_ROWS: usize = 5;

/// Where the pill sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPillPlace {
    /// In the title bar Parla draws, before the bell.
    Titlebar,
    /// At the right end of the centre pane's header row.
    Header,
}

/// The pill's place on this platform. Windows and Linux keep the system's
/// title bar, so the pill takes the header row there.
pub const CALL_PILL_PLACE: CallPillPlace = if cfg!(target_os = "macos") {
    CallPillPlace::Titlebar
} else {
    CallPillPlace::Header
};

/// The pill of each window that shows it in its header row.
#[derive(Default)]
struct HeaderPills(Vec<(WindowId, WeakEntity<CallPill>)>);

impl Global for HeaderPills {}

/// Puts `pill` at the right end of the header row in `window` (`None`: no
/// call). The caller repaints the window.
pub fn set_header_call_pill(window: WindowId, pill: Option<&Entity<CallPill>>, cx: &mut App) {
    let pills = &mut cx.default_global::<HeaderPills>().0;
    pills.retain(|(w, p)| *w != window && p.upgrade().is_some());
    if let Some(p) = pill {
        pills.push((window, p.downgrade()));
    }
}

/// The pill a header row in `window` ends with; `None` without a call, and
/// always where the pill sits in the title bar.
pub fn header_call_pill(window: &Window, cx: &App) -> Option<Entity<CallPill>> {
    let id = window.window_handle().window_id();
    cx.try_global::<HeaderPills>()?
        .0
        .iter()
        .find(|(w, _)| *w == id)
        .and_then(|(_, p)| p.upgrade())
}

/// The pill's panel opened or closed (a host with native views hides them
/// while it is open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPillEvent {
    Panel(bool),
}

pub struct CallPill {
    model: CallBarModel,
    /// This user, when the host knows who that is: the last avatar and row.
    me: Option<CallPerson>,
    open: bool,
    /// The panel was open when the mouse went down on the pill: that press
    /// already closed it (a press outside), so its click must not reopen it.
    open_at_down: bool,
    /// The main button.
    focus: FocusHandle,
    /// The picker's first row, focused when the picker opens.
    first_row: FocusHandle,
    /// The Devices button, which takes the focus back after a pick.
    devices_focus: FocusHandle,
    /// Move the focus into the picker on the next paint.
    focus_picker: bool,
    /// The people list, a tab stop only while it scrolls.
    people_focus: FocusHandle,
    people_scroll: ScrollHandle,
    /// The one-shot that repaints the time at the next whole second.
    tick: Option<Task<()>>,
    /// Tabular numerals, so the running time does not jitter (built once).
    tabular: FontFeatures,
    /// How many times the pill has rendered (a test hook).
    renders: usize,
}

impl EventEmitter<CallBarEvent> for CallPill {}
impl EventEmitter<CallPillEvent> for CallPill {}

impl CallPill {
    pub fn new(model: CallBarModel, me: Option<CallPerson>, cx: &mut Context<Self>) -> Self {
        Self {
            model,
            me,
            open: false,
            open_at_down: false,
            focus: cx.focus_handle().tab_stop(true),
            first_row: cx.focus_handle().tab_stop(true),
            devices_focus: cx.focus_handle().tab_stop(true),
            focus_picker: false,
            people_focus: cx.focus_handle().tab_stop(true),
            people_scroll: ScrollHandle::new(),
            tick: None,
            tabular: FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]),
            renders: 0,
        }
    }

    /// Takes the call's state; repaints only when it differs.
    pub fn set_call(
        &mut self,
        model: CallBarModel,
        me: Option<CallPerson>,
        cx: &mut Context<Self>,
    ) {
        if self.model != model || self.me != me {
            let was_picking = self.picking();
            self.model = model;
            self.me = me;
            self.focus_picker = self.open && !was_picking && self.picking();
            cx.notify();
        }
    }

    /// The panel is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// How many times the pill has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The elapsed-time timer is armed (tests).
    pub fn timer_armed(&self) -> bool {
        self.tick.is_some()
    }

    /// Opens or closes the panel. Closing it closes the device picker in it.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if !open && self.picking() {
            cx.emit(CallBarEvent::CloseDevices);
        }
        cx.emit(CallPillEvent::Panel(open));
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_open(!self.open, cx);
    }

    /// The device picker is open.
    fn picking(&self) -> bool {
        self.model
            .devices
            .as_ref()
            .is_some_and(|d| d.open.is_some())
    }

    /// The pill's accessible name: the call, its time or phase, how many
    /// people, and what a press does.
    pub fn label(&self, cx: &App) -> String {
        let v = call_bar_layout(&self.model, cx);
        let l = i18n::Translate::localizer(cx);
        let status = match &v.elapsed {
            Some(e) => format!("{e}, {}", self.count(cx)),
            None if self.model.phase == CallBarPhase::Live => self.count(cx),
            None => v.status,
        };
        t!(l, "call-pill-label", title = v.title, status = status).into_owned()
    }

    fn count(&self, cx: &App) -> String {
        let l = i18n::Translate::localizer(cx);
        t!(l, "call-bar-participants", count = self.model.participants).into_owned()
    }

    fn sync_tick(&mut self, cx: &mut Context<Self>) {
        let counting = self.model.phase == CallBarPhase::Live && self.model.started.is_some();
        if !counting || crate::motion(cx) == crate::Motion::Frozen {
            self.tick = None;
        } else if self.tick.is_none() {
            let wait = until_next_second(cx);
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |p, cx| {
                    // Cleared first: the repaint arms the next one if still live.
                    p.tick = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Scrolls the people list for a key; false for a key it does not take.
    fn scroll_people(&self, key: &str) -> bool {
        let max = self.people_scroll.max_offset().y;
        let mut offset = self.people_scroll.offset();
        offset.y = match key {
            "up" => offset.y + metrics::LAYOUT_CALL_PILL_ROW,
            "down" => offset.y - metrics::LAYOUT_CALL_PILL_ROW,
            "home" => gpui::Pixels::ZERO,
            "end" => -max,
            _ => return false,
        }
        .min(gpui::Pixels::ZERO)
        .max(-max);
        self.people_scroll.set_offset(offset);
        true
    }

    /// The people of the panel: those in the call, then this user.
    fn people_rows(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let error = theme.status().error;
        let l = i18n::Translate::localizer(&**cx);
        let scrolls = self.model.people.len() + usize::from(self.me.is_some()) > PANEL_ROWS;
        let you: SharedString = t!(l, "call-pill-you").into_owned().into();
        let mut list = div()
            .id("call-pill-people")
            .debug_selector(|| "call-pill-people".to_string())
            .role(gpui::Role::List)
            .aria_label(t!(l, "call-pill-people").into_owned())
            .flex()
            .flex_col()
            .max_h(metrics::LAYOUT_CALL_PILL_ROW * PANEL_ROWS as f32)
            .overflow_y_scroll()
            .track_scroll(&self.people_scroll)
            // The keyboard reaches the people under the fold.
            .when(scrolls, |d| {
                d.track_focus(&self.people_focus)
                    .rounded(metrics::RADIUS_SM)
                    .focus_visible(focus_style(colors))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if this.scroll_people(&e.keystroke.key) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
            });
        let rows = self
            .model
            .people
            .iter()
            .map(|p| (p, p.name.clone()))
            .chain(self.me.iter().map(|p| (p, you.clone())));
        for (i, (p, name)) in rows.enumerate() {
            let state = if p.muted {
                Some((t!(l, "call-pill-muted").into_owned(), error))
            } else if p.speaking {
                Some((t!(l, "call-pill-speaking").into_owned(), colors.text_muted))
            } else {
                None
            };
            list = list.child(
                div()
                    .id(("call-pill-person", i))
                    .debug_selector(move || format!("call-pill-person-{i}"))
                    .role(gpui::Role::ListItem)
                    .aria_label(match &state {
                        Some((s, _)) => [name.as_ref(), s.as_str()].join(", "),
                        None => name.to_string(),
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(metrics::LAYOUT_CALL_PILL_ROW)
                    .text_size(metrics::FONT_SIZE_SM)
                    .text_color(colors.text)
                    // The speaker's ring, a gap off the avatar; the word beside
                    // it says it too.
                    .child(
                        div()
                            .flex_none()
                            .p(metrics::SPACE_1)
                            .rounded(metrics::RADIUS_FLOATING)
                            .map(|d| {
                                speaking_ring(
                                    d,
                                    p.speaking,
                                    tokens.signal,
                                    gpui::transparent_black(),
                                )
                            })
                            .child(avatar_decorative(
                                p.name.clone(),
                                initials_shared(&p.name),
                                theme,
                                metrics::LAYOUT_AVATAR_MD,
                                None,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                            .child(name),
                    )
                    .children(state.map(|(text, color)| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(color)
                            .when(p.muted, |d| {
                                d.child(
                                    Icon::new(IconName::MicOff)
                                        .size(metrics::ICON_SIZE_SM)
                                        .color(color),
                                )
                            })
                            .child(text)
                    })),
            );
        }
        list.into_any_element()
    }

    /// The device picker, in the place of the people: microphones, speakers,
    /// then cameras when the call takes one (`cameras`).
    fn device_rows(&self, menu: &DeviceMenuView, cameras: bool, cx: &Context<Self>) -> AnyElement {
        let colors = *cx.theme().colors();
        let l = i18n::Translate::localizer(&**cx);
        let heading = |text: String| {
            div()
                .flex_none()
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .text_size(metrics::FONT_SIZE_XS)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .text_color(colors.text_muted)
                .child(text)
        };
        let group = |id: &'static str,
                     label: String,
                     rows: &[DeviceRow],
                     pick: fn(Option<SharedString>) -> CallBarEvent| {
            let mut group = div()
                .id(id)
                .role(gpui::Role::Group)
                .aria_label(label.clone())
                .flex()
                .flex_col()
                .flex_none()
                .child(heading(label));
            for (i, r) in rows.iter().enumerate() {
                let device = r.device.clone();
                let row = device_row((id, i), r, &colors);
                let row = if (id, i) == ("call-pill-input", 0) {
                    row.track_focus(&self.first_row)
                } else {
                    row.tab_stop(true).focusable()
                };
                group = group.child(on_activate(row, cx, move |this, window, cx| {
                    // The pick closes the picker and its rows go: the focus
                    // returns to the button that opened it.
                    window.focus(&this.devices_focus, cx);
                    cx.emit(pick(device.clone()));
                }));
            }
            group
        };
        div()
            .id("call-pill-devices-list")
            .debug_selector(|| "call-pill-devices-list".to_string())
            .flex()
            .flex_col()
            // Every row shows: Tab does not scroll, so a cut-off row would
            // take the focus unseen.
            .child(group(
                "call-pill-input",
                t!(l, "call-bar-device-input").into_owned(),
                &menu.inputs,
                CallBarEvent::PickInput,
            ))
            .child(group(
                "call-pill-output",
                t!(l, "call-bar-device-output").into_owned(),
                &menu.outputs,
                CallBarEvent::PickOutput,
            ))
            .when(cameras, |d| {
                d.child(group(
                    "call-pill-video-input",
                    t!(l, "call-bar-device-camera").into_owned(),
                    &menu.cameras,
                    CallBarEvent::PickCamera,
                ))
            })
            .into_any_element()
    }

    /// The controls of the panel in a row of equal buttons.
    fn panel_controls(&self, v: &CallBarLayout, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let error = theme.status().error;
        let l = i18n::Translate::localizer(&**cx);
        // `alert`: muted, in the error tint. `on`: a toggle that is pressed.
        let control = |id: &'static str,
                       icon: IconName,
                       label: String,
                       on: Option<bool>,
                       alert: bool,
                       event: CallBarEvent,
                       closes: bool| {
            let (bg, fg) = if alert {
                (muted_ground(&tokens), error)
            } else if on == Some(true) {
                (colors.element_selected, colors.text)
            } else {
                (tokens.bg_sunken, colors.text)
            };
            on_activate(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(metrics::LAYOUT_CALL_PILL_CONTROL)
                    .rounded(metrics::RADIUS_FLOATING)
                    .bg(bg)
                    .hover(move |s| {
                        s.bg(if alert {
                            danger_soft_hover(error)
                        } else {
                            colors.element_hover
                        })
                    })
                    .cursor_pointer()
                    .map(|d| {
                        if id == "call-pill-devices" {
                            d.track_focus(&self.devices_focus)
                        } else {
                            d.tab_stop(true).focusable()
                        }
                    })
                    .focus_visible(focus_style(&colors))
                    .tooltip(tooltip_shared(label.clone().into()))
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .when_some(on, |d, on| {
                        d.aria_toggled(if on {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                    })
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_LG).color(fg)),
                cx,
                move |this, window, cx| {
                    cx.emit(event.clone());
                    if closes {
                        // This button goes with the panel.
                        window.focus(&this.focus, cx);
                        this.set_open(false, cx);
                    }
                },
            )
        };
        let mut row = div()
            .debug_selector(|| "call-pill-controls".to_string())
            .flex()
            .gap(metrics::SPACE_3);
        if let MuteControl::Button { label, muted } = &v.mute {
            row = row.child(control(
                "call-pill-panel-mute",
                if *muted {
                    IconName::MicOff
                } else {
                    IconName::Mic
                },
                label.clone(),
                None,
                *muted,
                CallBarEvent::ToggleMute,
                false,
            ));
        }
        if let Some(video) = &v.video {
            let button = |id, b: &VideoButton, icon, event| {
                (!b.hidden)
                    .then(|| control(id, icon, b.label.clone(), Some(b.on), false, event, false))
            };
            row = row
                .children(button(
                    "call-pill-camera",
                    &video.camera,
                    if video.camera.on {
                        IconName::Video
                    } else {
                        IconName::VideoOff
                    },
                    CallBarEvent::ToggleCamera,
                ))
                .children(button(
                    "call-pill-screen",
                    &video.screen,
                    IconName::Screen,
                    CallBarEvent::ToggleScreen,
                ));
        }
        if let Some(devices) = &v.devices {
            row = row.child(control(
                "call-pill-devices",
                IconName::Sliders,
                t!(l, "call-pill-devices").into_owned(),
                Some(devices.open.is_some()),
                false,
                // The pill has one list for all: closing must name the list
                // that is open.
                CallBarEvent::ToggleDevices(devices.open.unwrap_or(DevicePanel::Audio)),
                false,
            ));
        }
        if v.show_window {
            row = row.child(control(
                "call-pill-window",
                IconName::External,
                t!(l, "call-bar-show-window").into_owned(),
                None,
                false,
                CallBarEvent::ShowWindow,
                true,
            ));
        }
        if v.open_in_browser {
            row = row.child(control(
                "call-pill-browser",
                IconName::Globe,
                t!(l, "call-bar-open-in-browser").into_owned(),
                None,
                false,
                CallBarEvent::OpenInBrowser,
                true,
            ));
        }
        row.into_any_element()
    }

    /// The panel under the pill.
    fn panel(&self, v: &CallBarLayout, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let (error, success) = (theme.status().error, theme.status().success);
        let live = self.model.phase == CallBarPhase::Live;
        let l = i18n::Translate::localizer(&**cx);
        let status = match &v.elapsed {
            Some(e) => format!("{e} \u{b7} {}", self.count(cx)),
            None if live => self.count(cx),
            None => v.status.clone(),
        };
        let head = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(|| "call-pill-title".to_string())
                            .truncate()
                            .text_size(metrics::FONT_SIZE_LG)
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(v.title.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "call-pill-status".to_string())
                            .truncate()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .font_features(self.tabular.clone())
                            .child(status),
                    ),
            )
            .when(live, |d| {
                d.child(
                    live_pill(
                        t!(l, "live-call-card-live").to_uppercase(),
                        success,
                        tokens.success_soft,
                    )
                    .debug_selector(|| "call-pill-live".to_string()),
                )
            });
        let middle = match v.devices.as_ref().filter(|d| d.open.is_some()) {
            Some(menu) => {
                let cameras = v.video.as_ref().is_some_and(|v| !v.camera.hidden);
                Some(self.device_rows(menu, cameras, cx))
            }
            None if self.model.people.is_empty() && self.me.is_none() => None,
            None => Some(self.people_rows(cx)),
        };
        // A refused camera or screen says why; a call window that owns the
        // microphone says where to mute.
        let note = v
            .video
            .as_ref()
            .and_then(|video| video.note())
            .map(|(_, text)| (text.to_string(), error))
            .or(match &v.mute {
                MuteControl::InCallWindow(text) => Some((text.clone(), colors.text_muted)),
                MuteControl::Button { .. } => None,
            });
        let leave_label = t!(l, "call-bar-leave").into_owned();
        let leave = v.controls.then(|| {
            on_activate(
                div()
                    .id("call-pill-panel-leave")
                    .debug_selector(|| "call-pill-panel-leave".to_string())
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(metrics::SPACE_3)
                    .w_full()
                    .h(metrics::LAYOUT_CALL_PILL_CONTROL)
                    .rounded(metrics::RADIUS_FLOATING)
                    .bg(error)
                    .hover(move |s| s.bg(danger_hover(error)))
                    .text_color(tokens.danger_text)
                    .text_size(metrics::FONT_SIZE_SM)
                    .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&colors))
                    .role(gpui::Role::Button)
                    .aria_label(leave_label.clone())
                    .child(
                        Icon::new(IconName::PhoneOff)
                            .size(metrics::ICON_SIZE_MD)
                            .color(tokens.danger_text),
                    )
                    .child(leave_label),
                cx,
                |_, _, cx| cx.emit(CallBarEvent::Leave),
            )
        });
        let panel = div()
            .id("call-pill-panel")
            .debug_selector(|| "call-pill-panel".to_string())
            .role(gpui::Role::Group)
            .aria_label(v.title.clone())
            .occlude()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .w(metrics::LAYOUT_CALL_PILL_PANEL)
            .mt(metrics::SPACE_3)
            .p(metrics::LAYOUT_COMPACT_PAD)
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .map(floating)
            .text_color(colors.text)
            // Not the pill's semibold.
            .font_weight(metrics::FONT_WEIGHT_REGULAR)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.set_open(false, cx)))
            .child(head)
            .children(middle)
            .children(note.map(|(text, color)| {
                div()
                    .debug_selector(|| "call-pill-note".to_string())
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(color)
                    .child(text)
            }))
            .when(v.controls, |d| d.child(self.panel_controls(v, cx)))
            .children(leave);
        // Under the pill, right-aligned with it, painted above everything.
        gpui::deferred(div().absolute().top_full().right_0().child(panel)).into_any_element()
    }
}

impl Render for CallPill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        self.sync_tick(cx);
        if std::mem::take(&mut self.focus_picker) && self.open && self.picking() {
            window.focus(&self.first_row, cx);
        }
        let v = call_bar_layout(&self.model, cx);
        let panel = self.open.then(|| self.panel(&v, cx));
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let error = theme.status().error;
        let live = self.model.phase == CallBarPhase::Live;
        // Green once live, the away colour while connecting (the words beside
        // it say which).
        let mark = if live {
            tokens.presence_active
        } else {
            tokens.presence_away
        };
        // The title bar is on the sidebar's dark ground, a header row is not.
        let (text, hover) = match CALL_PILL_PLACE {
            CallPillPlace::Titlebar => (tokens.sidebar_text_strong, tokens.sidebar_hover),
            CallPillPlace::Header => (colors.text, colors.element_hover),
        };
        let l = i18n::Translate::localizer(&**cx);
        let time = match (&v.elapsed, live) {
            (Some(e), _) => e.clone(),
            (None, true) => t!(l, "live-call-card-live").into_owned(),
            (None, false) => v.status.clone(),
        };
        // This user keeps the last avatar, whoever else is hidden.
        let total = self.model.people.len() + usize::from(self.me.is_some());
        let others = MAX_PILL_AVATARS - usize::from(self.me.is_some());
        let narrow = window.viewport_size().width < metrics::LAYOUT_CALL_PILL_NARROW;
        let avatars = (total > 0 && !narrow).then(|| {
            let faces = self.model.people.iter().take(others).chain(&self.me);
            let more = total.saturating_sub(MAX_PILL_AVATARS);
            div()
                .debug_selector(|| "call-pill-avatars".to_string())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_2)
                .children(faces.map(|p| {
                    avatar_decorative(
                        p.name.clone(),
                        initials_shared(&p.name),
                        &theme,
                        metrics::LAYOUT_AVATAR_2XS,
                        None,
                    )
                }))
                .when(more > 0, |d| {
                    d.child(t!(l, "call-bar-more", count = more).into_owned())
                })
        });
        let label = self.label(cx);
        let main = div()
            .id("call-pill-main")
            .debug_selector(|| "call-pill-main".to_string())
            .track_focus(&self.focus)
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .h(metrics::LAYOUT_CALL_PILL_BUTTON)
            .pl(metrics::SPACE_4)
            .pr(metrics::SPACE_3)
            .rounded(metrics::RADIUS_FULL)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(self.open, |d| d.bg(hover))
            .focus_visible(focus_style(&colors))
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_expanded(self.open)
            .child(
                div()
                    .flex_none()
                    .size(metrics::SPACE_4)
                    .rounded(metrics::RADIUS_FULL)
                    .bg(mark),
            )
            .child(
                div()
                    .debug_selector(|| "call-pill-time".to_string())
                    .flex_none()
                    .font_features(self.tabular.clone())
                    .child(time),
            )
            .children(avatars)
            .child(
                Icon::new(IconName::ChevDown)
                    .size(metrics::ICON_SIZE_SM)
                    .color(text),
            )
            // Capture phase: the panel's press-outside close also runs in
            // capture, after this one (the panel paints later).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.open_at_down = this.open))
            // A press released elsewhere sends no click to use the mark up: it
            // must not swallow a later Enter or Space.
            .capture_key_down(cx.listener(|this, _, _, _| this.open_at_down = false));
        let main = on_activate(main, cx, |this, _, cx| {
            if !std::mem::take(&mut this.open_at_down) {
                this.toggle(cx);
            }
        });
        let round = |id: &'static str,
                     icon: IconName,
                     label: String,
                     bg: gpui::Hsla,
                     fg: gpui::Hsla,
                     over: gpui::Hsla,
                     edge: gpui::Hsla| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_CALL_PILL_BUTTON)
                .rounded(metrics::RADIUS_FULL)
                .bg(bg)
                .border_1()
                .border_color(gpui::transparent_black())
                .hover(move |s| s.bg(over).border_color(edge))
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(label.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(label)
                .child(Icon::new(icon).size(metrics::ICON_SIZE_BASE).color(fg))
        };
        let mute = match &v.mute {
            MuteControl::Button { label, muted } if v.controls => {
                let (icon, bg, fg, over, edge) = if *muted {
                    (
                        IconName::MicOff,
                        muted_ground(&tokens),
                        error,
                        // The soft ground stays under the icon (a tint of the
                        // error colour has no contrast on the dark title bar):
                        // an edge shows the hover.
                        muted_ground(&tokens),
                        error,
                    )
                } else {
                    (
                        IconName::Mic,
                        gpui::transparent_black(),
                        text,
                        hover,
                        gpui::transparent_black(),
                    )
                };
                Some(on_activate(
                    round("call-pill-mute", icon, label.clone(), bg, fg, over, edge),
                    cx,
                    |_, _, cx| cx.emit(CallBarEvent::ToggleMute),
                ))
            }
            _ => None,
        };
        let leave = v.controls.then(|| {
            on_activate(
                round(
                    "call-pill-leave",
                    IconName::PhoneOff,
                    t!(l, "call-bar-leave").into_owned(),
                    error,
                    tokens.danger_text,
                    danger_hover(error),
                    gpui::transparent_black(),
                ),
                cx,
                |_, _, cx| cx.emit(CallBarEvent::Leave),
            )
        });
        div()
            .id("call-pill")
            .debug_selector(|| "call-pill".to_string())
            .role(gpui::Role::Group)
            .aria_label(t!(l, "call-pill-group").into_owned())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_2)
            .h(metrics::LAYOUT_CALL_PILL_HEIGHT)
            .px(metrics::SPACE_1)
            .rounded(metrics::RADIUS_FULL)
            .border_1()
            .border_color(call_mark_ground(mark))
            .bg(call_mark_ground(mark))
            .text_size(metrics::FONT_SIZE_XS)
            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
            .text_color(text)
            // The ground around it may drag the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Escape closes the picker, then the panel, wherever the focus is
            // in the pill.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key != "escape" || !this.open {
                    return;
                }
                if this.picking() {
                    cx.emit(CallBarEvent::CloseDevices);
                    window.focus(&this.devices_focus, cx);
                } else {
                    this.set_open(false, cx);
                    window.focus(&this.focus, cx);
                }
                cx.stop_propagation();
            }))
            .child(main)
            .children(mute)
            .children(leave)
            .children(panel)
    }
}
