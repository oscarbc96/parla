//! The incoming-live call banner: who is calling (their avatar ringed in the
//! presence colour), a "Call · ringing" line, a round Decline button and
//! Join. Pure view; the shell owns the ring and decides when it is shown.
//!
//! The banner slides in once and the two rings pulse while it is drawn. The
//! pulse is a view of its own, so its steps repaint only the rings, and it
//! goes (with its frames) when the banner does.

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Context, IntoElement, Pixels,
    Render, RenderOnce, SharedString, Window, div, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::call_motion::{quiet, slide_down};
use crate::icon::{Icon, IconName};

/// Steps in one pulse of the rings.
const STEPS: usize = 12;

/// What the banner shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingBannerData {
    /// Who is ringing.
    pub caller: SharedString,
}

/// Renders the banner. `on_join` and `on_decline` run on the buttons.
pub fn ring_banner<J, D>(
    data: &RingBannerData,
    on_join: J,
    on_decline: D,
    cx: &App,
) -> impl IntoElement + use<J, D>
where
    J: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    D: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let theme = cx.theme().clone();
    let colors = theme.colors();
    let tokens = parla_tokens(&theme);
    let l = i18n::Translate::localizer(cx);
    // The caller's avatar in their colour, with two fading presence rings
    // around it (the board's pulse).
    let avatar = div()
        .debug_selector(|| "ring-avatar".to_string())
        .relative()
        .flex_none()
        .size(metrics::LAYOUT_AVATAR_RING)
        .child(crate::message_row::avatar_sized(
            &data.caller,
            &theme,
            metrics::LAYOUT_AVATAR_RING,
            None,
        ))
        .child(Pulse);
    let decline_label: SharedString = t!(l, "ring-banner-decline").into_owned().into();
    // The raised card of the board's incoming-live call ring.
    let card = div()
        .debug_selector(|| "ring-banner".to_string())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .w_full()
        .max_w(metrics::LAYOUT_DIALOG_MD)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_4)
        .text_size(metrics::font_size_md())
        .text_color(colors.text)
        .bg(colors.elevated_surface_background)
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .rounded(metrics::radius_tile())
        .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
        .child(avatar)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .debug_selector(|| "ring-title".to_string())
                        .truncate()
                        .font_weight(metrics::font_weight_bold())
                        .text_size(metrics::font_size_lg())
                        .child(
                            t!(l, "ring-banner-text", caller = data.caller.to_string())
                                .into_owned(),
                        ),
                )
                .child(
                    div()
                        .debug_selector(|| "ring-detail".to_string())
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .min_w_0()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(
                            Icon::new(IconName::Phone)
                                .size(metrics::ICON_SIZE_SM)
                                .color(colors.text_muted),
                        )
                        .child(
                            div()
                                .truncate()
                                .child(t!(l, "ring-banner-detail").into_owned()),
                        ),
                ),
        )
        .child(
            // A round icon button; its name is the label and the tooltip.
            div()
                .id("ring-decline")
                .debug_selector(|| "ring-decline".to_string())
                .role(gpui::Role::Button)
                .aria_label(decline_label.clone())
                .tooltip(crate::reactions::tooltip_shared(decline_label))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::SPACE_10)
                .rounded(metrics::radius_full())
                .bg(theme.status().error)
                .cursor_pointer()
                .hover(move |s| crate::controls::hover_fill(s, tokens.custom_danger_hover()))
                .child(
                    Icon::new(IconName::PhoneOff)
                        .size(metrics::ICON_SIZE_LG)
                        .color(tokens.danger_text),
                )
                .on_click(on_decline),
        )
        .child(
            div()
                .id("ring-join")
                .debug_selector(|| "ring-join".to_string())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_3)
                .h(metrics::SPACE_10)
                .px(metrics::SPACE_6)
                .rounded(metrics::radius_full())
                .bg(theme.status().success)
                .text_color(tokens.on_success)
                .font_weight(metrics::font_weight_medium())
                .cursor_pointer()
                .hover(move |s| crate::controls::hover_fill(s, tokens.custom_success_hover()))
                .child(
                    Icon::new(IconName::Phone)
                        .size(metrics::ICON_SIZE_MD)
                        .color(tokens.on_success),
                )
                .child(t!(l, "ring-banner-join").into_owned())
                .on_click(on_join),
        );
    // A floating card over the top of the main column (board `.ring`: 12px
    // from the top, centred, with the large shadow); the host places it in
    // a positioned column so nothing below moves.
    // Deferred so it paints above whatever the column draws after it.
    gpui::deferred(
        div()
            .absolute()
            .top(metrics::SPACE_6)
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .px(metrics::SPACE_5)
            .child(SlideIn(card.into_any_element())),
    )
}

/// The card, sliding in when it first appears. Whether it moves is decided
/// then: a window that is activated later does not replay it.
#[derive(IntoElement)]
struct SlideIn(AnyElement);

impl RenderOnce for SlideIn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let moves = window.use_keyed_state("ring-slide", cx, |window, cx| !quiet(window, cx));
        let row = div().flex().justify_center().w_full().child(self.0);
        if *moves.read(cx) {
            slide_down(row, true)
        } else {
            row.into_any_element()
        }
    }
}

/// Holds the pulse view for as long as the banner is drawn.
#[derive(IntoElement)]
struct Pulse;

impl RenderOnce for Pulse {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rings = window.use_keyed_state("ring-pulse", cx, |_, _| RingPulse);
        div().absolute().top_0().left_0().size_full().child(rings)
    }
}

#[cfg(feature = "test-support")]
thread_local! {
    static PULSE_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times the ring pulse has rendered on this thread (tests only).
#[cfg(feature = "test-support")]
pub fn ring_pulse_renders() -> usize {
    PULSE_RENDERS.with(|r| r.get())
}

/// The two rings around the caller. Still when nothing should move.
struct RingPulse;

fn rings((inner, outer): (gpui::Hsla, gpui::Hsla), strength: f32) -> gpui::Div {
    let ring = |inset: Pixels, radius: Pixels, color: gpui::Hsla| {
        div()
            .absolute()
            .top(-inset)
            .left(-inset)
            .right(-inset)
            .bottom(-inset)
            .rounded(radius)
            .border(metrics::border_width_strong())
            .border_color(color.opacity(strength))
    };
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(ring(metrics::SPACE_2, metrics::radius_lg(), inner))
        .child(ring(metrics::SPACE_4, metrics::radius_xl(), outer))
}

impl Render for RingPulse {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "test-support")]
        PULSE_RENDERS.with(|r| r.set(r.get() + 1));
        let tokens = parla_tokens(cx.theme());
        let colors = (tokens.call_ring_inner, tokens.call_ring_outer);
        let root = div().relative().size_full();
        if quiet(window, cx) {
            return root.child(rings(colors, 1.0));
        }
        root.child(
            div().size_full().child(
                rings(colors, 1.0).with_animation(
                    "ring-pulse",
                    Animation::new(metrics::duration_typing_pulse())
                        .repeat()
                        .with_steps(STEPS),
                    move |_, t| rings(colors, 1.0 - 0.6 * (std::f32::consts::PI * t).sin()),
                ),
            ),
        )
    }
}
