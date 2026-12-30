//! Full-bleed window chrome. On macOS the system titlebar is transparent and
//! our content extends to the top edge. The main window draws a 44 px titlebar
//! (back, forward, search pill, pause bell) across the top; every other window
//! reserves a 32 px strip per column that drags the window and zooms it on
//! double-click. [`options`] centres the traffic lights in whichever one the
//! window uses. Elsewhere the native titlebar stays and nothing is reserved.

use std::rc::Rc;

use gpui::{
    App, ClickEvent, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _,
    TitlebarOptions, Window, WindowControlArea, div, point, prelude::FluentBuilder as _, px,
};
use themes::{ActiveTheme as _, parla_tokens};

/// Height of the reserved top strip on macOS (aligned with the traffic lights).
pub const MAC_TOP_INSET: Pixels = themes::metrics::LAYOUT_MAC_TOP_INSET;
/// Left offset of the traffic lights on macOS.
pub const MAC_TRAFFIC_LIGHTS_LEFT: f32 = 16.0;
/// Diameter of a traffic light.
const MAC_LIGHT_SIZE: f32 = 14.0;

/// Top offset that centres the lights in a strip of `strip_height`.
pub fn traffic_lights_top(strip_height: Pixels) -> f32 {
    ((strip_height.as_f32() - MAC_LIGHT_SIZE) / 2.0).round()
}

/// The strip the window buttons of an open window are centred in, so they can
/// follow a theme that changes `layout.titlebar`.
pub struct Lights(Pixels);

impl Default for Lights {
    fn default() -> Self {
        Self(themes::metrics::layout_titlebar())
    }
}

impl Lights {
    /// The new position of the window buttons, once per height change.
    pub fn moved(&mut self) -> Option<Point<Pixels>> {
        let strip = themes::metrics::layout_titlebar();
        (std::mem::replace(&mut self.0, strip) != strip).then(|| lights_position(strip))
    }

    /// Call from the window's render: moves its buttons after a height change.
    pub fn follow(&mut self, window: &Window) {
        let at = self.moved();
        #[cfg(target_os = "macos")]
        if let Some(at) = at {
            window.set_traffic_light_position(at);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (at, window);
    }
}

/// Height of the top strip for the current platform (zero off macOS).
pub fn top_inset() -> Pixels {
    px(top_inset_for(cfg!(target_os = "macos")))
}

/// Pure form of [`top_inset`] for tests.
pub fn top_inset_for(macos: bool) -> f32 {
    if macos { MAC_TOP_INSET.as_f32() } else { 0.0 }
}

/// Where the window buttons sit in a strip of `strip_height`.
fn lights_position(strip_height: Pixels) -> Point<Pixels> {
    point(
        px(MAC_TRAFFIC_LIGHTS_LEFT),
        px(traffic_lights_top(strip_height)),
    )
}

/// Titlebar options for a window whose top strip is `strip_height` tall: the
/// main window passes [`themes::metrics::layout_titlebar()`], the others
/// [`MAC_TOP_INSET`].
pub fn options(strip_height: Pixels) -> Option<TitlebarOptions> {
    let at = lights_position(strip_height);
    let mac = cfg!(target_os = "macos");
    Some(TitlebarOptions {
        title: Some("Parla".into()),
        appears_transparent: mac,
        traffic_light_position: mac.then_some(at),
    })
}

/// Makes `d` drag the window and zoom it on double-click. A no-op off macOS.
pub fn draggable(d: Div) -> Div {
    if !cfg!(target_os = "macos") {
        return d;
    }
    d.window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |ev, window, _| {
            if ev.click_count >= 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

/// A drag and double-click-to-zoom strip. Empty (zero height) off macOS.
pub fn strip() -> Div {
    draggable(div().w_full().flex_none().h(top_inset()))
}

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// What the titlebar buttons do. Cheap to clone: the callbacks and labels are
/// shared.
#[derive(Clone)]
pub struct BarActions {
    pub back: Click,
    pub forward: Click,
    pub search: Click,
    pub pause: Click,
    pub help: Click,
    pub can_back: bool,
    pub can_forward: bool,
    /// Notifications are paused for the workspace: the bell is crossed out.
    pub paused: bool,
    /// Placeholder of the search pill ("Search <workspace>").
    pub search_label: SharedString,
    pub back_label: SharedString,
    pub forward_label: SharedString,
    pub pause_label: SharedString,
    pub help_label: SharedString,
    /// The search pill's key cap ([`search_key`]).
    pub search_key: Rc<components::keycap::Glyphs>,
}

/// The quick switcher's key as the search pill draws it. Its spoken name is in
/// the app's language, so it is built again when that changes.
pub fn search_key(cx: &App) -> Rc<components::keycap::Glyphs> {
    let key = format!("{}K", components::keycap::COMMAND);
    Rc::new(components::keycap::Glyphs::new(key, cx))
}

/// The pause button's icon: a bell, crossed out while notifications are paused.
pub fn pause_icon(paused: bool) -> components::icon::IconName {
    if paused {
        components::icon::IconName::BellOff
    } else {
        components::icon::IconName::Bell
    }
}

/// Room the system's window controls take at each end of the titlebar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowControls {
    pub left: Pixels,
    pub right: Pixels,
}

impl WindowControls {
    /// The traffic lights (cluster width plus its inset).
    pub const MAC: Self = Self {
        left: themes::metrics::LAYOUT_TITLEBAR_LIGHTS,
        right: Pixels::ZERO,
    };
}

/// The widths of the search field and of the room for the call pill.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarFit {
    /// `None`: no room for the field, its icon button takes its place.
    search: Option<Pixels>,
    call: Pixels,
}

/// Shares out a titlebar `width` wide. The search field is centred in the
/// window, so half of it and all of the pill share the room right of the
/// centre. As that room shrinks both lose width together down to the field's
/// minimum, then the pill its avatars and chevron, then the field its text.
fn bar_fit(width: Pixels, controls: WindowControls, call: bool) -> BarFit {
    use themes::metrics as m;
    // Two buttons at each end, a gap before each and one beside the field.
    let buttons = m::LAYOUT_TITLEBAR_BUTTON * 2.0 + m::SPACE_3 * 2.0;
    let left = width / 2.0 - controls.left.max(m::SPACE_5) - buttons;
    let right = width / 2.0 - controls.right - m::SPACE_5 - buttons;
    let (most, least) = (m::LAYOUT_TITLEBAR_SEARCH, m::LAYOUT_TITLEBAR_SEARCH_MIN);
    let field = |half: Pixels| Some((half * 2.0).min(most)).filter(|w| *w >= least);
    if !call {
        return BarFit {
            search: field(left.min(right)),
            call: Pixels::ZERO,
        };
    }
    // The pill has a gap of its own.
    let room = right - m::SPACE_3;
    let roomy = most / 2.0 + m::LAYOUT_CALL_PILL_MAX;
    let tight = least / 2.0 + m::LAYOUT_CALL_PILL_FEW;
    let half = if room >= tight {
        let t = ((room - tight) / (roomy - tight)).min(1.0);
        least / 2.0 + (most - least) / 2.0 * t
    } else {
        least / 2.0
    };
    match field(half.min(left)).filter(|w| room - *w / 2.0 >= m::LAYOUT_CALL_PILL_MIN) {
        Some(w) => BarFit {
            search: Some(w),
            call: (room - w / 2.0).min(m::LAYOUT_CALL_PILL_MAX),
        },
        None => BarFit {
            search: None,
            call: (room - m::LAYOUT_TITLEBAR_BUTTON / 2.0).min(m::LAYOUT_CALL_PILL_COMPACT),
        },
    }
}

/// The main window's titlebar (macOS): drag area with the traffic lights at
/// the left, back and forward, a search pill in the middle of the window, the
/// running call's pill and the pause-notifications bell. `width` is the
/// window's.
pub fn bar(
    actions: BarActions,
    call: Option<gpui::Entity<components::CallPill>>,
    controls: WindowControls,
    width: Pixels,
    cx: &mut App,
) -> Div {
    let fit = bar_fit(width, controls, call.is_some());
    if let Some(call) = &call {
        call.update(cx, |pill, cx| pill.set_room(fit.call, cx));
    }
    let t = parla_tokens(cx.theme());
    // The board's titlebar controls sit on a white-8% wash, rounder than 6 px.
    let control_ground = t.titlebar_control_background;
    let disabled = cx.theme().colors().opacity.disabled.unwrap_or(0.45);
    let button = |id: &'static str,
                  icon: components::icon::IconName,
                  label: SharedString,
                  on: Click,
                  enabled: bool| {
        div()
            .id(ElementId::Name(id.into()))
            .debug_selector(move || id.to_string())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(themes::metrics::text_rows(
                themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                &[themes::metrics::font_size_xl()],
            ))
            .rounded(themes::metrics::radius_chrome())
            .text_size(themes::metrics::font_size_xl())
            .text_color(t.sidebar_muted)
            .when(!enabled, |d| d.opacity(disabled))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |h| h.bg(control_ground).text_color(t.sidebar_text_strong))
            })
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .aria_disabled(!enabled)
            .tooltip(components::reactions::tooltip_shared(label.clone()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(enabled, |d| d.on_click(move |e, w, cx| on(e, w, cx)))
            .child(
                div()
                    .debug_selector(move || format!("{id}-icon"))
                    .flex_none()
                    .child(
                        components::icon::Icon::new(icon)
                            .size(themes::metrics::ICON_SIZE_LG)
                            .color(t.sidebar_muted),
                    ),
            )
    };
    let search = actions.search.clone();
    // Keys are drawn as glyphs, never as text: the UI font has no ⌘ or ⇧.
    // The pill opens the quick switcher (`cmd-k`), like the sidebar's field.
    let field = match fit.search {
        None => button(
            "titlebar-search",
            components::icon::IconName::Search,
            actions.search_label,
            search,
            true,
        ),
        Some(width) => div()
            .id("titlebar-search")
            .debug_selector(|| "titlebar-search".into())
            .flex()
            .items_center()
            .gap(themes::metrics::SPACE_3)
            .w(width)
            .h(themes::metrics::ruled_rows(
                themes::metrics::LAYOUT_TITLEBAR_BUTTON,
                &[themes::metrics::font_size_sm()],
                themes::metrics::border_width_hairline() * 2.0,
            ))
            .px(themes::metrics::SPACE_4)
            .rounded(themes::metrics::radius_chrome())
            .border(themes::metrics::border_width_hairline())
            .border_color(t.sidebar_border)
            .bg(control_ground)
            .text_size(themes::metrics::font_size_sm())
            .text_color(t.sidebar_muted)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .role(gpui::Role::Button)
            .aria_label(actions.search_label.clone())
            .on_click(move |e, w, cx| search(e, w, cx))
            .child(
                div()
                    .debug_selector(|| "titlebar-search-icon".to_string())
                    .flex_none()
                    .child(
                        components::icon::Icon::new(components::icon::IconName::Search)
                            .size(themes::metrics::ICON_SIZE_BASE)
                            .color(t.sidebar_muted),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(actions.search_label),
            )
            .child(
                div()
                    .debug_selector(|| "titlebar-search-kbd".to_string())
                    .flex_none()
                    .child(components::keycap::kbd_glyphs(
                        &actions.search_key,
                        t.sidebar_border,
                        t.sidebar_muted,
                    )),
            ),
    };
    div()
        .debug_selector(|| "titlebar".into())
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |ev, window, _| {
            if ev.click_count >= 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(themes::metrics::SPACE_3)
        .w_full()
        .h(themes::metrics::layout_titlebar())
        .pl(controls.left.max(themes::metrics::SPACE_5))
        .pr(controls.right + themes::metrics::SPACE_5)
        .bg(t.sidebar_rail)
        .border_b(themes::metrics::border_width_hairline())
        .border_color(t.sidebar_border)
        .text_color(t.sidebar_text)
        .child(button(
            "titlebar-back",
            components::icon::IconName::ArrowLeft,
            actions.back_label,
            actions.back,
            actions.can_back,
        ))
        .child(button(
            "titlebar-forward",
            components::icon::IconName::ArrowRight,
            actions.forward_label,
            actions.forward,
            actions.can_forward,
        ))
        // Laid out from the window, not from what the other parts leave.
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(field),
        )
        .child(div().flex_1())
        .children(call.map(|pill| div().flex().flex_none().max_w(fit.call).child(pill)))
        .child(button(
            "titlebar-pause",
            pause_icon(actions.paused),
            actions.pause_label,
            actions.pause,
            true,
        ))
        .child(button(
            "titlebar-help",
            components::icon::IconName::Info,
            actions.help_label,
            actions.help,
            true,
        ))
}

/// A column body without a strip: the titlebar spans the window above it. It
/// shrinks to the room under that titlebar, however tall its content is.
pub fn body(content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(div().flex_1().min_h_0().min_w_0().child(content))
}

/// Wraps a column body under the strip: strip on top, content below.
pub fn column(content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(strip())
        .child(div().flex_1().min_h_0().min_w_0().child(content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inset_per_platform() {
        assert_eq!(top_inset_for(true), 32.0);
        assert_eq!(top_inset_for(false), 0.0);
    }

    #[test]
    fn the_field_gives_way_before_the_pill_clips() {
        use themes::metrics as m;
        let fit = |w: f32, right: f32| {
            let controls = WindowControls {
                left: px(0.0),
                right: px(right),
            };
            bar_fit(px(w), controls, true)
        };
        let wide = fit(1400.0, 0.0);
        assert_eq!(wide.search, Some(m::LAYOUT_TITLEBAR_SEARCH));
        assert_eq!(wide.call, m::LAYOUT_CALL_PILL_MAX);
        // At the minimum window: a field and a pill without avatars.
        let least = fit(800.0, 0.0);
        assert_eq!(least.search, Some(m::LAYOUT_TITLEBAR_SEARCH_MIN));
        assert!(least.call >= m::LAYOUT_CALL_PILL_COMPACT && least.call < m::LAYOUT_CALL_PILL_FEW);
        // With window controls at the right only the icon fits.
        let icon = fit(800.0, 138.0);
        assert_eq!(icon.search, None);
        assert!(icon.call >= m::LAYOUT_CALL_PILL_MIN);
        // Neither grows as the window narrows, until the field is an icon.
        let mut last = wide;
        for w in (800..1400).rev() {
            let now = fit(w as f32, 0.0);
            assert!(now.search <= last.search && now.call <= last.call, "{w}");
            last = now;
        }
    }

    #[test]
    fn the_pause_button_shows_a_bell_off_while_paused() {
        assert_eq!(pause_icon(false), components::icon::IconName::Bell);
        assert_eq!(pause_icon(true), components::icon::IconName::BellOff);
    }

    #[test]
    fn traffic_lights_are_centred_in_their_strip() {
        for strip in [themes::metrics::layout_titlebar(), MAC_TOP_INSET] {
            let y = traffic_lights_top(strip);
            let below = strip.as_f32() - (y + MAC_LIGHT_SIZE);
            assert!((y - below).abs() <= 1.0, "strip {strip:?}: {y} vs {below}");
        }
        assert_eq!(traffic_lights_top(themes::metrics::layout_titlebar()), 15.0);
        assert_eq!(traffic_lights_top(MAC_TOP_INSET), 9.0);
    }
}
