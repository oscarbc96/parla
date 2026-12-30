//! The mini call window: a small always-on-top window for a running call
//! (board CallWindows "Mini call window"). The active speaker fills it (their
//! camera when the host gives a stage, else their initials and "Ada is
//! speaking"; the call's title and who is in it when nobody speaks), with a
//! button back to the full call window in the corner and a compact row under
//! it: the call's title, Mute, the camera and Leave.
//!
//! Like the call bar it is a plain view over a [`CallBarModel`] and emits the
//! bar's [`CallBarEvent`]s, so the host runs them the same way; Expand is
//! [`CallBarEvent::ShowWindow`]. It also holds the call window's header tools
//! ([`call_window_tools`]): Keep on top and Mini window.

use gpui::{
    AnyElement, AnyView, App, Context, EventEmitter, IntoElement, Render, Window, div, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials;
use crate::call_bar::{CallBarEvent, CallBarModel, MuteControl, call_bar_layout};
use crate::call_motion::{IconFades, Toggle, crossfade, quiet};
use crate::controls::{focus_style, on_activate, on_activate_app};
use crate::icon::{Icon, IconName};
use crate::reactions::tooltip_shared;

/// What the mini window's stage shows when it has no video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MiniFace {
    /// The speaker's initials, or the first person's when nobody speaks.
    pub initials: String,
    /// "Ada is speaking", or the participant count.
    pub line: String,
    /// Someone is speaking (the stage is ringed).
    pub speaking: bool,
}

/// The mini window's content, for painting and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallMiniLayout {
    /// The call's title ("#general call").
    pub title: String,
    pub face: MiniFace,
    /// Mute's label and state; `None` without a mute control.
    pub mute: Option<(String, bool)>,
    /// The camera button's label and whether it is on; `None` without one.
    pub camera: Option<(String, bool)>,
    /// Leave and the controls are offered (not while leaving).
    pub controls: bool,
}

pub struct CallMini {
    model: CallBarModel,
    /// The host's video of the speaker; painted while `show_stage`.
    stage: Option<AnyView>,
    show_stage: bool,
    /// How many times the view has rendered (a test hook).
    renders: usize,
    icons: IconFades,
}

impl EventEmitter<CallBarEvent> for CallMini {}

impl CallMini {
    pub fn new(model: CallBarModel, stage: Option<AnyView>) -> Self {
        Self {
            model,
            stage,
            show_stage: false,
            renders: 0,
            icons: IconFades::default(),
        }
    }

    pub fn model(&self) -> &CallBarModel {
        &self.model
    }

    /// The stage is painted instead of the initials (tests).
    pub fn shows_stage(&self) -> bool {
        self.show_stage && self.stage.is_some()
    }

    /// How many times the view has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The call changed: the new model, and whether the speaker has video.
    pub fn set_model(&mut self, model: CallBarModel, show_stage: bool, cx: &mut Context<Self>) {
        if self.model != model || self.show_stage != show_stage {
            self.model = model;
            self.show_stage = show_stage;
            cx.notify();
        }
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleMute);
    }

    pub fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleCamera);
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::Leave);
    }

    /// Back to the full call window.
    pub fn expand(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ShowWindow);
    }

    pub fn layout(&self, cx: &App) -> CallMiniLayout {
        let l = i18n::Translate::localizer(cx);
        let bar = call_bar_layout(&self.model, cx);
        let speaker = self.model.people.iter().find(|p| p.speaking);
        let face = match speaker {
            Some(p) => MiniFace {
                initials: initials(&p.name),
                line: t!(l, "call-bar-speaking", name = p.name.to_string()).into_owned(),
                speaking: true,
            },
            None => MiniFace {
                initials: self
                    .model
                    .people
                    .first()
                    .map(|p| initials(&p.name))
                    .unwrap_or_default(),
                line: t!(l, "call-bar-participants", count = self.model.participants).into_owned(),
                speaking: false,
            },
        };
        CallMiniLayout {
            title: bar.title,
            face,
            mute: match bar.mute {
                MuteControl::Button { label, muted } => Some((label, muted)),
                MuteControl::InCallWindow(_) | MuteControl::Hidden => None,
            },
            camera: bar
                .video
                .as_ref()
                .filter(|v| !v.camera.hidden)
                .map(|v| (v.camera.label.clone(), v.camera.on)),
            controls: bar.controls,
        }
    }
}

/// The height of the mini window's bar.
pub fn bar_height() -> gpui::Pixels {
    metrics::ruled_rows(
        metrics::LAYOUT_CALL_MINI_BAR_HEIGHT,
        &[metrics::font_size_xs()],
        metrics::border_width_hairline(),
    )
}

impl Render for CallMini {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let v = self.layout(cx);
        self.icons.sync(
            v.mute.as_ref().map(|(_, muted)| *muted),
            v.camera.as_ref().map(|(_, on)| *on),
            quiet(window, cx),
            |m: &mut Self| &mut m.icons.marks,
            cx,
        );
        let theme = cx.theme().clone();
        let tokens = parla_tokens(&theme);
        let colors = *theme.colors();
        let error = theme.status().error;
        let l = i18n::Translate::localizer(&**cx);
        let size = metrics::ICON_SIZE_LG;
        let colour = |soft: bool| {
            if soft {
                error
            } else {
                tokens.sidebar_text_strong
            }
        };
        let control = |id: &'static str, icon: AnyElement, label: String, soft: bool| {
            let bg = if soft {
                tokens.danger_soft
            } else {
                tokens.sidebar_hover
            };
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_CALL_BUTTON)
                .rounded(metrics::radius_md())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(label.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(label)
                // A press does not drag the window.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .bg(bg)
                .hover(move |s| {
                    if soft {
                        s.bg(tokens.danger_soft_hover)
                    } else {
                        s.bg(tokens.sidebar_active)
                    }
                })
                .child(icon)
        };
        let stage = if self.shows_stage() {
            div()
                .size_full()
                .children(self.stage.clone())
                .into_any_element()
        } else {
            div()
                .debug_selector(|| "call-mini-face".to_string())
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(metrics::SPACE_4)
                .bg(tokens.bg_sunken)
                .when(v.face.speaking, |d| {
                    d.border(metrics::border_width_strong())
                        .border_color(tokens.signal)
                })
                .when(!v.face.initials.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(metrics::LAYOUT_AVATAR_CARD)
                            .rounded(metrics::radius_lg())
                            .bg(tokens.sidebar_active)
                            .text_color(tokens.sidebar_text_strong)
                            .text_size(metrics::font_size_xl())
                            .font_weight(metrics::font_weight_semibold())
                            .child(v.face.initials.clone()),
                    )
                })
                .child(
                    div()
                        .debug_selector(|| "call-mini-line".to_string())
                        .max_w_full()
                        .px(metrics::SPACE_4)
                        .truncate()
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .text_color(colors.text)
                        .child(v.face.line.clone()),
                )
                .into_any_element()
        };
        let expand_label = t!(l, "call-mini-expand").into_owned();
        let expand = on_activate(
            div()
                .id("call-mini-expand")
                .debug_selector(|| "call-mini-expand".to_string())
                .absolute()
                .top(metrics::SPACE_4)
                .right(metrics::SPACE_4)
                .flex()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_TITLEBAR_BUTTON)
                .rounded(metrics::radius_md())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(expand_label.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(expand_label)
                // The control row's ground, so it reads over a camera or the
                // initials in both appearances.
                .bg(tokens.sidebar_background)
                .hover(|s| s.bg(tokens.sidebar_active))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Icon::new(IconName::External)
                        .size(metrics::ICON_SIZE_BASE)
                        .color(tokens.sidebar_text_strong),
                ),
            cx,
            |this, _, cx| this.expand(cx),
        );
        let mut row = div()
            .debug_selector(|| "call-mini-controls".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_3)
            .w_full()
            .h(bar_height())
            .px(metrics::SPACE_5)
            .bg(tokens.sidebar_background)
            .border_t(metrics::border_width_hairline())
            .border_color(tokens.sidebar_border)
            .child(
                div()
                    .debug_selector(|| "call-mini-title".to_string())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.sidebar_muted)
                    .child(v.title.clone()),
            );
        if v.controls {
            if let Some((label, muted)) = v.mute.clone() {
                let (to, from) = if muted {
                    (IconName::MicOff, IconName::Mic)
                } else {
                    (IconName::Mic, IconName::MicOff)
                };
                let icon = crossfade(
                    "call-mini-mute-fading",
                    self.icons.epoch(Toggle::Mute),
                    from,
                    to,
                    size,
                    colour(muted),
                );
                row = row.child(on_activate(
                    control("call-mini-mute", icon, label, muted),
                    cx,
                    |this, _, cx| this.toggle_mute(cx),
                ));
            }
            if let Some((label, on)) = v.camera.clone() {
                let (to, from) = if on {
                    (IconName::Video, IconName::VideoOff)
                } else {
                    (IconName::VideoOff, IconName::Video)
                };
                let icon = crossfade(
                    "call-mini-camera-fading",
                    self.icons.epoch(Toggle::Camera),
                    from,
                    to,
                    size,
                    colour(false),
                );
                row = row.child(on_activate(
                    control("call-mini-camera", icon, label, false).aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    }),
                    cx,
                    |this, _, cx| this.toggle_camera(cx),
                ));
            }
            let leave = t!(l, "call-bar-leave").into_owned();
            row = row.child(on_activate(
                div()
                    .id("call-mini-leave")
                    .debug_selector(|| "call-mini-leave".to_string())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(metrics::LAYOUT_CALL_BUTTON)
                    .px(metrics::SPACE_4)
                    .rounded(metrics::radius_md())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&colors))
                    .tooltip(tooltip_shared(leave.clone().into()))
                    .role(gpui::Role::Button)
                    .aria_label(leave)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .bg(error)
                    .hover(move |s| crate::controls::hover_fill(s, tokens.custom_danger_hover()))
                    .child(
                        Icon::new(IconName::PhoneOff)
                            .size(metrics::ICON_SIZE_LG)
                            .color(tokens.danger_text),
                    ),
                cx,
                |this, _, cx| this.leave(cx),
            ));
        }
        div()
            .debug_selector(|| "call-mini".to_string())
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(stage)
                    .child(expand),
            )
            .child(row)
    }
}

/// The call window's header tools, at the right of its title strip: Keep on
/// top (a toggle, signal-tinted while on) and Mini window (board CallWindows).
/// A press does not drag the window.
pub fn call_window_tools(
    keep_on_top: bool,
    on_keep: impl Fn(&mut Window, &mut App) + 'static,
    on_mini: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let l = i18n::Translate::localizer(cx);
    let keep = t!(l, "call-window-keep-on-top").into_owned();
    let mini = t!(l, "call-window-mini").into_owned();
    let (fg, bg) = if keep_on_top {
        (tokens.signal_text, Some(tokens.signal_soft))
    } else {
        (colors.text_muted, None)
    };
    let toggle = on_activate_app(
        div()
            .id("call-window-keep-on-top")
            .debug_selector(|| "call-window-keep-on-top".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_2)
            .h(metrics::text_rows(
                metrics::SPACE_8,
                &[metrics::font_size_xs()],
            ))
            .px(metrics::SPACE_3)
            .rounded(metrics::radius_md())
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(focus_style(&colors))
            .role(gpui::Role::Switch)
            .aria_label(keep.clone())
            .aria_toggled(if keep_on_top {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .when_some(bg, |d, bg| d.bg(bg))
            .when(!keep_on_top, |d| d.hover(|s| s.bg(colors.element_hover)))
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_semibold())
            .text_color(fg)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Icon::new(IconName::Pin)
                    .size(metrics::ICON_SIZE_SM)
                    .color(fg),
            )
            .child(keep),
        on_keep,
    );
    let mini = on_activate_app(
        div()
            .id("call-window-mini")
            .debug_selector(|| "call-window-mini".to_string())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(metrics::SPACE_8)
            .rounded(metrics::radius_md())
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(focus_style(&colors))
            .role(gpui::Role::Button)
            .aria_label(mini.clone())
            .tooltip(tooltip_shared(mini.into()))
            .hover(|s| s.bg(colors.element_hover))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Icon::new(IconName::Layers)
                    .size(metrics::ICON_SIZE_BASE)
                    .color(colors.text_muted),
            ),
        on_mini,
    );
    div()
        .debug_selector(|| "call-window-tools".to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_2)
        .pr(metrics::SPACE_4)
        .child(mini)
        .child(toggle)
}

/// "4 in the call": how many people the call reports, for the call
/// window's header.
pub fn call_window_people_label(count: u32, cx: &App) -> String {
    let l = i18n::Translate::localizer(cx);
    t!(l, "call-bar-participants", count = count).into_owned()
}

/// Whether the call window is wide enough (its default width or more) for
/// the extras that would crowd a narrow one: the header's people count and
/// the control row's shortcut hint. A resize repaints every view, so reading
/// it while painting stays current.
pub fn call_window_wide(window: &Window) -> bool {
    window.viewport_size().width >= metrics::LAYOUT_CALL_WINDOW_WIDTH
}

/// The call window's people count (board LiveCall header, "4 in call"),
/// shown left of the header's tools; `None` until the call reports anyone.
pub fn call_window_people(count: u32, cx: &App) -> Option<gpui::Div> {
    (count > 0).then(|| {
        div()
            .debug_selector(|| "call-window-people".to_string())
            .flex_none()
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_semibold())
            .text_color(cx.theme().colors().text_muted)
            .child(call_window_people_label(count, cx))
    })
}
