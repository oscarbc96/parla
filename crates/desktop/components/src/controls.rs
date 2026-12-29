//! Shared controls (sign-in screens, composer): buttons, check boxes, field frames and
//! the keyboard focus ring. Presentation only; the screens own the behaviour.
//! Every colour comes from the active theme and every size from
//! `themes::metrics`.

use gpui::{
    Action, BoxShadow, ClickEvent, Div, FocusHandle, Global, Hsla as Colour, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement as _, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Subscription, Window, div, point, prelude::*, px,
};
use themes::{ThemeColors, metrics};

use crate::timeline::OpenActions;

pub use themes::Shadow;

/// How prominent a button is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one action the screen wants (filled).
    Primary,
    /// An alternative or a way back (outlined).
    Secondary,
}

/// The focus ring inside a focused control's frame: `ring.width` wide (2 px by
/// default) in `border.focused`, `ring.offset` in from the edge.
pub fn ring(colors: &ThemeColors) -> Vec<BoxShadow> {
    focus_ring(colors.border_focused, colors.background)
}

/// [`ring`] in `color`, for a surface with its own focus colour; `gap` fills
/// the `ring.offset` between the edge and the ring.
pub fn focus_ring(color: Colour, gap: Colour) -> Vec<BoxShadow> {
    let width = px(themes::ring_width());
    let offset = px(themes::ring_offset());
    let inside = |color, spread| band_shadow(color, spread, true);
    if offset == px(0.0) {
        return vec![inside(color, width)];
    }
    // Later shadows paint over earlier ones.
    vec![inside(color, offset + width), inside(gap, offset)]
}

/// A solid band around (or `inset`, inside) an element: a selection or cutout
/// ring. `width` is its design width, which grows in proportion to
/// `ring.width`.
// design: allow the signature of a shadow helper
pub fn ring_band(color: Colour, width: gpui::Pixels, inset: bool) -> BoxShadow {
    let scale = themes::ring_width() / themes::DEFAULT_RING_WIDTH;
    band_shadow(color, width * scale, inset)
}

// design: allow the signature of a shadow helper
fn band_shadow(color: Colour, spread: gpui::Pixels, inset: bool) -> BoxShadow {
    // design: allow the one place a ring is built; its width comes from the theme
    BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: spread,
        inset,
    }
}

/// The theme's shadow of `step`, or GPUI's preset when it sets none.
pub fn shadow(step: Shadow) -> Vec<BoxShadow> {
    match themes::theme_shadow(step) {
        Some(None) => Vec::new(),
        Some(Some(s)) => vec![
            // design: allow the one place a shadow is built from the theme
            BoxShadow {
                color: s.color,
                offset: point(px(s.x), px(s.y)),
                blur_radius: px(s.blur),
                spread_radius: px(s.spread),
                inset: false,
            },
        ],
        None => preset(step),
    }
}

/// GPUI's own preset, so an unset key draws as before.
fn preset(step: Shadow) -> Vec<BoxShadow> {
    let style = StyleRefinement::default();
    let mut style = match step {
        // design: allow the default of the theme's shadow.sm
        Shadow::Sm => style.shadow_sm(),
        // design: allow the default of the theme's shadow.md
        Shadow::Md => style.shadow_md(),
        // design: allow the default of the theme's shadow.lg
        Shadow::Lg => style.shadow_lg(),
        // design: allow the default of the theme's shadow.2xl
        Shadow::Xl2 => style.shadow_2xl(),
    };
    style.box_shadow.take().unwrap_or_default()
}

/// A panel that floats over the window: the shadow of a popover.
pub fn floating<E: Styled>(panel: E) -> E {
    panel.shadow(shadow(Shadow::Lg))
}

/// Style applied while a control has the keyboard focus: the frame border goes
/// transparent and the ring shows inside it (the board's `.input:focus`).
pub fn focus_style(colors: &ThemeColors) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    let colors = *colors;
    move |s| {
        s.border_color(gpui::transparent_black())
            .shadow(ring(&colors))
    }
}

/// A button that is a keyboard tab stop with the focus ring. A disabled one
/// is dimmed and neither takes focus nor clicks.
pub fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    kind: ButtonKind,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let label = label.into();
    button_frame(id, kind, enabled, colors)
        .aria_label(label.clone())
        .child(label)
}

/// A [`button`] without its label, for one that carries icons too.
pub fn button_frame(
    id: impl Into<gpui::ElementId>,
    kind: ButtonKind,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let (fill, border, text) = match kind {
        ButtonKind::Primary => (
            colors.element_background,
            colors.element_background,
            colors.text_on_accent,
        ),
        ButtonKind::Secondary => (colors.surface_background, colors.border, colors.text),
    };
    div()
        .id(id)
        .role(gpui::Role::Button)
        .flex()
        .items_center()
        .justify_center()
        .min_h(metrics::LAYOUT_INPUT_MIN)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_2)
        .rounded(metrics::radius_md())
        .border_1()
        .border_color(border)
        .bg(fill)
        .text_color(text)
        .text_size(metrics::font_size_md())
        .font_weight(metrics::font_weight_medium())
        .when(enabled, |d| {
            d.cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(colors))
                .press_inset(px(1.0), crate::motion::feedback())
        })
        .when(!enabled, |d| {
            // Half-strength colours, not element opacity: GPUI Fast applies
            // opacity to each paint, so a border the colour of the fill drew
            // as a darker outline and the label dimmed twice. A secondary
            // button dims its label like on main; a primary one keeps its
            // full-strength label on the dimmed fill.
            d.bg(dimmed(fill, colors.opacity))
                .border_color(match kind {
                    ButtonKind::Primary => gpui::transparent_black(),
                    ButtonKind::Secondary => dimmed(border, colors.opacity),
                })
                .when(kind == ButtonKind::Secondary, |d| {
                    d.text_color(dimmed(text, colors.opacity))
                })
        })
}

/// A colour at the theme's disabled strength (half), for a disabled
/// control's fill and border.
pub fn dimmed(c: Colour, o: themes::Opacities) -> Colour {
    c.opacity(o.disabled.unwrap_or(0.5))
}

/// The hover look of a solid button: the theme's hover colour, else the
/// button at [`themes::HOVER_FADE`].
pub fn hover_fill(s: gpui::StyleRefinement, custom: Option<Colour>) -> gpui::StyleRefinement {
    match custom {
        Some(fill) => s.bg(fill),
        None => s.opacity(themes::HOVER_FADE),
    }
}

/// A filled button in the danger colour (`status.error`, text `danger_text`;
/// AA in both themes) for a step that cannot be undone, such as Archive.
pub fn danger_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    enabled: bool,
    theme: &themes::Theme,
) -> Stateful<Div> {
    let fill = theme.status().error;
    button(id, label, ButtonKind::Primary, enabled, theme.colors())
        .bg(if enabled {
            fill
        } else {
            dimmed(fill, theme.colors().opacity)
        })
        .border_color(if enabled {
            fill
        } else {
            gpui::transparent_black()
        })
        .text_color(themes::parla_tokens(theme).danger_text)
}

/// [`button`] in the small size (board `btn-sm`): 28pt high, XS type.
pub fn button_small(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    kind: ButtonKind,
    colors: &ThemeColors,
) -> Stateful<Div> {
    button(id, label, kind, true, colors)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_0)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
}

/// [`danger_button`] in the small size (board `btn-danger btn-sm`).
pub fn danger_button_small(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    enabled: bool,
    theme: &themes::Theme,
) -> Stateful<Div> {
    danger_button(id, label, enabled, theme)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_0)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
}

/// [`button_small`] with a leading icon (the board's `btn-sm` with an icon):
/// the glyph takes the label's colour.
pub fn small_button_with_icon(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    kind: ButtonKind,
    colors: &ThemeColors,
) -> Stateful<Div> {
    let glyph = crate::icon::Icon::new(icon)
        .size(metrics::ICON_SIZE_SM)
        .color(small_button_glyph_color(kind, colors));
    small_button_with_glyph(id, glyph, label, kind, colors)
}

/// The colour of the glyph in a small button of `kind`.
// design: allow the return type, not a colour literal
pub fn small_button_glyph_color(kind: ButtonKind, colors: &ThemeColors) -> gpui::Hsla {
    match kind {
        ButtonKind::Primary => colors.text_on_accent,
        ButtonKind::Secondary => colors.text,
    }
}

/// [`small_button_with_icon`] with the glyph element supplied by the caller.
pub fn small_button_with_glyph(
    id: impl Into<gpui::ElementId>,
    glyph: impl IntoElement,
    label: impl Into<gpui::SharedString>,
    kind: ButtonKind,
    colors: &ThemeColors,
) -> Stateful<Div> {
    button_frame(id, kind, true, colors)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py_0()
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
        .gap(metrics::SPACE_4)
        .child(glyph)
        .child(label.into())
}

/// [`small_button_with_icon`] for a destructive action that is not the
/// screen's main one (board `btn-sm` with `danger` text): the outlined frame
/// with the label and glyph in `danger` (`status.error`).
pub fn danger_small_button_with_icon(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    colors: &ThemeColors,
    danger: gpui::Hsla,
) -> Stateful<Div> {
    button_frame(id, ButtonKind::Secondary, true, colors)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py_0()
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
        .text_color(danger)
        .gap(metrics::SPACE_4)
        .child(
            crate::icon::Icon::new(icon)
                .size(metrics::ICON_SIZE_SM)
                .color(danger),
        )
        .child(label.into())
}

/// An icon-only button: a titlebar-button sized hit target with `icon` in muted
/// text, the hover ground and the focus ring, a tab stop that Enter and Space
/// activate. `label` is required: it names the control (tooltip) since the icon
/// carries no text. Callers add `.debug_selector(..)` and the like.
pub fn icon_button(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    colors: &ThemeColors,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    icon_button_sized(id, icon, label, IconButtonSize::Large, colors, on_activate)
}

/// Size of an [`icon_button`]: `Large` for panel and titlebar headers, `Small`
/// for controls inside a chip (a bookmark chip's remove).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconButtonSize {
    /// 18px glyph in a 28px target.
    Large,
    /// 14px glyph in a target shorter than a 26px chip.
    Small,
}

/// [`icon_button`] with an explicit [`IconButtonSize`].
pub fn icon_button_sized(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    size: IconButtonSize,
    colors: &ThemeColors,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    icon_button_styled(id, icon, label, size, None, false, colors, on_activate)
}

/// [`icon_button_sized`] with a glyph colour (muted text by default) and an
/// `active` state that keeps the selected ground, for a toggle such as the
/// header's details button.
#[allow(clippy::too_many_arguments)]
pub fn icon_button_styled(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    size: IconButtonSize,
    glyph_color: Option<gpui::Hsla>,
    active: bool,
    colors: &ThemeColors,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    icon_button_styled_hover(
        id,
        icon,
        label,
        size,
        glyph_color,
        active,
        colors.element_hover,
        colors,
        on_activate,
    )
}

/// [`icon_button_styled`] with its own hover ground (a control on the dark
/// media viewer). GPUI allows one hover style per element, so callers pass
/// it here instead of adding a second.
#[allow(clippy::too_many_arguments)]
pub fn icon_button_styled_hover(
    id: impl Into<gpui::ElementId>,
    icon: crate::icon::IconName,
    label: impl Into<gpui::SharedString>,
    size: IconButtonSize,
    glyph_color: Option<gpui::Hsla>,
    active: bool,
    hover: gpui::Hsla,
    colors: &ThemeColors,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let glyph = match size {
        IconButtonSize::Large => metrics::ICON_SIZE_LG,
        IconButtonSize::Small => metrics::ICON_SIZE_SM,
    };
    let color = glyph_color.unwrap_or(colors.text_muted);
    icon_button_with_glyph(
        id,
        label,
        size,
        active,
        hover,
        colors,
        crate::icon::Icon::new(icon).size(glyph).color(color),
        on_activate,
    )
}

/// [`icon_button_styled_hover`] with the glyph element supplied by the
/// caller (a copy button swaps its icon for a check).
#[allow(clippy::too_many_arguments)]
pub fn icon_button_with_glyph(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    size: IconButtonSize,
    active: bool,
    hover: gpui::Hsla,
    colors: &ThemeColors,
    glyph: impl IntoElement,
    on_activate: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let target = match size {
        IconButtonSize::Large => metrics::LAYOUT_TITLEBAR_BUTTON,
        IconButtonSize::Small => metrics::LAYOUT_ICON_BUTTON_SM,
    };
    let label: gpui::SharedString = label.into();
    on_activate_app(
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(target)
            .rounded(metrics::radius_md())
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(focus_style(colors))
            .when(active, |d| d.bg(colors.element_selected))
            .hover(move |d| d.bg(hover))
            .hover_fade(crate::motion::feedback())
            .tooltip(crate::reactions::tooltip_shared(label))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .debug_selector(|| "icon-button-glyph".into())
                    .child(glyph),
            ),
        on_activate,
    )
}

/// Sizes a [`button`] like the composer Send: compact row height, small type.
pub fn compact(el: Stateful<Div>) -> Stateful<Div> {
    el.min_h(metrics::layout_row_compact())
        .py_0()
        .px(metrics::SPACE_5)
        .text_size(metrics::font_size_xs())
}

/// Keeps a mouse press on `el` from moving the keyboard focus to it, so
/// clicking a button next to a text field leaves the caret where it was. Tab
/// and Enter or Space still reach it.
pub(crate) fn no_focus_on_click(el: Stateful<Div>) -> Stateful<Div> {
    el.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
        window.prevent_default();
    })
}

/// GPUI also clicks a focused element when Enter or Space is released. A
/// button that acts on the press skips that second click. Mouse and
/// accessibility clicks arrive as mouse clicks.
pub fn is_key_release(ev: &ClickEvent) -> bool {
    matches!(ev, ClickEvent::Keyboard(_))
}

/// The element a bound key is being held on, until its release or until the
/// focus leaves it.
#[derive(Default)]
struct HeldAction(Option<(FocusHandle, Subscription)>);

impl Global for HeldAction {}

/// [`InteractiveElement::on_action`], once per key press. An action does not
/// say whether its key is held, so a repeat is told by the focus not having
/// moved and no key having been released since.
pub(crate) fn on_action_once<A: Action>(
    el: Stateful<Div>,
    f: impl Fn(&A, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    el.on_action(move |action: &A, window, cx| {
        if let Some(focused) = window.focused(cx) {
            let held = cx.try_global::<HeldAction>().and_then(|h| h.0.as_ref());
            if held.is_some_and(|(handle, _)| *handle == focused) {
                return;
            }
            let left = window.on_focus_out(&focused, cx, |_, _, cx| {
                cx.default_global::<HeldAction>().0 = None;
            });
            cx.default_global::<HeldAction>().0 = Some((focused, left));
        }
        f(action, window, cx);
    })
    .on_key_up(|_, _, cx| {
        if cx.has_global::<HeldAction>() {
            cx.global_mut::<HeldAction>().0 = None;
        }
    })
}

/// Runs `f` when `el` is clicked, or Enter or Space is pressed while it has the
/// focus.
pub(crate) fn on_activate<T: 'static>(
    el: Stateful<Div>,
    cx: &gpui::Context<T>,
    f: impl Fn(&mut T, &mut Window, &mut gpui::Context<T>) + 'static,
) -> Stateful<Div> {
    let f = std::rc::Rc::new(f);
    let on_key = f.clone();
    el.on_click(cx.listener({
        let f = f.clone();
        move |this, ev: &ClickEvent, window, cx| {
            if !is_key_release(ev) {
                f(this, window, cx);
            }
        }
    }))
    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
        let k = &ev.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
            return;
        }
        if matches!(k.key.as_str(), "enter" | "space") {
            // Shift+Enter on a button neither activates it nor reaches a
            // parent's Enter handler; a held key does not repeat it.
            if !k.modifiers.shift && !ev.is_held {
                on_key(this, window, cx);
            }
            cx.stop_propagation();
        }
    }))
}

/// Like [`on_activate`] for a callback that needs no view: runs `f` on a click,
/// or on Enter or Space while focused (modifiers ignored, Shift+Enter swallowed).
pub fn on_activate_app(
    el: Stateful<Div>,
    f: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let f = std::rc::Rc::new(f);
    let on_key = f.clone();
    el.on_click(move |ev, window, cx| {
        if !is_key_release(ev) {
            f(window, cx);
        }
    })
    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
        let k = &ev.keystroke;
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
            return;
        }
        if matches!(k.key.as_str(), "enter" | "space") {
            if !k.modifiers.shift && !ev.is_held {
                on_key(window, cx);
            }
            cx.stop_propagation();
        }
    })
}

/// [`on_activate`] for a row of a menu drawn inside the timeline, where Enter
/// is bound to the message's actions ([`OpenActions`]). Bindings are dispatched
/// before key listeners, so the focused row takes the action too.
pub(crate) fn on_menu_row<T: 'static>(
    el: Stateful<Div>,
    cx: &gpui::Context<T>,
    f: impl Fn(&mut T, &mut Window, &mut gpui::Context<T>) + 'static,
) -> Stateful<Div> {
    let f = std::rc::Rc::new(f);
    let by_action = f.clone();
    on_action_once(
        on_activate(el, cx, move |this, w, cx| f(this, w, cx)),
        cx.listener(move |this, _: &OpenActions, window, cx| by_action(this, window, cx)),
    )
}

/// [`on_menu_row`] for a callback that needs no view.
pub fn on_menu_row_app(
    el: Stateful<Div>,
    f: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    let f = std::rc::Rc::new(f);
    let by_action = f.clone();
    on_action_once(
        on_activate_app(el, move |w, cx| f(w, cx)),
        move |_: &OpenActions, window, cx| by_action(window, cx),
    )
}

/// A check box: ticked shows a check mark on the accent fill. `border` is the
/// theme's `border_control` colour (3:1 on every ground) for the unticked box.
pub fn check_box(
    id: impl Into<gpui::ElementId>,
    ticked: bool,
    colors: &ThemeColors,
    border: Colour,
) -> Div {
    check_box_sized(
        id.into(),
        ticked,
        metrics::SPACE_7,
        metrics::radius_sm(),
        colors,
        border,
    )
}

/// The 16 px check box of the composer's broadcast option (board: 16 px,
/// radius 4).
pub(crate) fn check_box_small(
    id: impl Into<gpui::ElementId>,
    ticked: bool,
    colors: &ThemeColors,
    border: Colour,
) -> Div {
    check_box_sized(
        id.into(),
        ticked,
        metrics::SPACE_6,
        metrics::radius_xs(),
        colors,
        border,
    )
}

/// A check box of `size` and `radius`.
fn check_box_sized(
    id: gpui::ElementId,
    ticked: bool,
    size: gpui::Pixels,
    radius: gpui::Pixels,
    colors: &ThemeColors,
    border: Colour,
) -> Div {
    check_box_parts(
        id,
        ticked,
        size,
        radius,
        BoxColors {
            fill: colors.element_background,
            ground: colors.surface_background,
            mark: colors.text_on_accent,
            border,
        },
    )
}

/// The colours of a check box, for callers that hold them apart from a theme
/// (the rich-text renderer): the ticked fill, the unticked ground, the check
/// mark and the unticked border.
#[derive(Clone, Copy)]
pub(crate) struct BoxColors {
    pub fill: Colour,
    pub ground: Colour,
    pub mark: Colour,
    pub border: Colour,
}

/// A check box of `size` and `radius` in `c`.
pub(crate) fn check_box_parts(
    id: gpui::ElementId,
    ticked: bool,
    size: gpui::Pixels,
    radius: gpui::Pixels,
    c: BoxColors,
) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(radius)
        .border_1()
        .border_color(if ticked { c.fill } else { c.border })
        .bg(if ticked { c.fill } else { c.ground })
        .text_color(c.mark)
        .text_size(metrics::font_size_xs())
        .font_weight(metrics::font_weight_medium())
        .child(CheckMark {
            id,
            ticked,
            colour: c.mark,
        })
}

/// The check mark, drawn from the left as the box is ticked.
#[derive(IntoElement)]
struct CheckMark {
    id: gpui::ElementId,
    ticked: bool,
    colour: Colour,
}

impl RenderOnce for CheckMark {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let id = gpui::ElementId::NamedChild(std::sync::Arc::new(self.id), "mark".into());
        #[cfg(any(test, feature = "test-support"))]
        let selector = format!("{id}");
        let shown = crate::motion::toggle(id, self.ticked, window, cx);
        let mark = div()
            .flex()
            .flex_none()
            .w(metrics::ICON_SIZE_SM * shown)
            .overflow_hidden()
            .children((shown > 0.0).then(|| {
                div().flex_none().child(
                    crate::icon::Icon::new(crate::icon::IconName::Check)
                        .size(metrics::ICON_SIZE_SM)
                        .color(self.colour),
                )
            }));
        #[cfg(any(test, feature = "test-support"))]
        let mark = mark.debug_selector(move || selector);
        mark
    }
}

/// The 16 px check box (see [`check_box_small`]) in explicit colours.
pub(crate) fn check_box_small_parts(
    id: impl Into<gpui::ElementId>,
    ticked: bool,
    c: BoxColors,
) -> Div {
    check_box_parts(id.into(), ticked, metrics::SPACE_6, metrics::radius_xs(), c)
}

/// The frame around a text field; `focused` draws the focus ring. `border` is
/// the theme's `border_control` colour (3:1 on every ground).
pub(crate) fn field_frame(focused: bool, colors: &ThemeColors, border: Colour) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(metrics::SPACE_10)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_2)
        .rounded(metrics::radius_md())
        .border_1()
        .border_color(border)
        .bg(colors.surface_background)
        .text_size(metrics::font_size_md())
        .when(focused, |d| {
            d.border_color(gpui::transparent_black())
                .shadow(ring(colors))
        })
}

/// An empty or error state: a centred title in strong text and one muted
/// line (the States board). Callers add an action as a child.
pub fn empty_state(title: String, hint: String, colors: &ThemeColors) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(metrics::SPACE_2)
        .py(metrics::SPACE_11)
        .child(
            div()
                .text_size(metrics::font_size_md())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                .child(title),
        )
        .child(
            div()
                .text_size(metrics::font_size_xs())
                .text_color(colors.text_muted)
                .child(hint),
        )
}

/// A card that groups text: surface fill, hairline border, large radius.
pub(crate) fn card(colors: &ThemeColors) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_6)
        .rounded(metrics::radius_lg())
        .border_1()
        .border_color(colors.border)
        .bg(colors.surface_background)
}

/// A banner for a failed step, in the error colour.
pub(crate) fn error_banner(
    message: impl Into<gpui::SharedString>,
    error: Colour,
    colors: &ThemeColors,
) -> impl IntoElement {
    div()
        .flex()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_5)
        .rounded(metrics::radius_md())
        .border_1()
        .border_color(error)
        .bg(colors.surface_background)
        .text_color(error)
        .text_size(metrics::font_size_sm())
        .child(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use themes::ActiveTheme as _;

    fn label_color(el: Stateful<Div>) -> Option<Colour> {
        let mut el = el;
        el.style().text.color
    }

    fn colors(cx: &mut gpui::TestAppContext) -> ThemeColors {
        cx.update(themes::init_default);
        cx.update(|cx| *cx.theme().colors())
    }

    #[gpui::test]
    fn a_disabled_secondary_button_dims_its_label(cx: &mut gpui::TestAppContext) {
        let colors = colors(cx);
        assert_eq!(
            label_color(button("b", "Label", ButtonKind::Secondary, false, &colors)),
            Some(dimmed(colors.text, colors.opacity))
        );
        // A primary button keeps its full-strength label on the dimmed fill.
        assert_eq!(
            label_color(button("b", "Label", ButtonKind::Primary, false, &colors)),
            Some(colors.text_on_accent)
        );
        assert_eq!(
            label_color(button("b", "Label", ButtonKind::Secondary, true, &colors)),
            Some(colors.text)
        );
    }

    #[gpui::test]
    fn a_danger_button_uses_the_theme_danger_text(cx: &mut gpui::TestAppContext) {
        cx.update(themes::init_default);
        let theme = cx.update(|cx| cx.theme().clone());
        let text = themes::parla_tokens(&theme).danger_text;
        assert_eq!(
            label_color(danger_button("b", "Delete", true, &theme)),
            Some(text)
        );
        assert_eq!(
            label_color(danger_button_small("b", "Delete", true, &theme)),
            Some(text)
        );
    }
}
