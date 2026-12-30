//! The resize handle (of the sidebar, the side panel and the split panes), the
//! rail's show/hide control and the live region that tells screen readers the
//! sidebar closed or opened. Presentation only: the host owns the sizes (the
//! sidebar's in [`crate::sidebar_resize::SidebarWidth`]) and feeds them the
//! drag, the keys and the double click reported here.

use gpui::{
    App, Axis, Div, InteractiveElement, IntoElement, KeyDownEvent, ParentElement as _, Pixels,
    Render, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*,
    px, relative,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::icon::{Icon, IconName};

/// Debug selector of the resize handle.
pub const HANDLE_SELECTOR: &str = "sidebar-resize-handle";
/// Debug selector of the rail's show/hide control.
pub const TOGGLE_SELECTOR: &str = "sidebar-toggle";

/// Payload of a drag that started on the handle. The host listens for
/// `on_drag_move::<SidebarEdgeDrag>` on its root and `on_drop` to end it.
pub struct SidebarEdgeDrag;

/// Debug selector of the side panel's resize handle.
pub const PANEL_HANDLE_SELECTOR: &str = "side-panel-resize-handle";

/// Payload of a drag that started on the side panel's handle.
pub struct PanelEdgeDrag;

/// What the handle asks the host for besides dragging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HandleAction {
    /// Back to the default width (double click).
    Reset,
    /// Widen (positive) or narrow by this many keyboard steps.
    Step(i32),
    /// Home: the narrowest width.
    Min,
    /// End: the widest width.
    Max,
    /// The pointer went down this far right of (under) the edge, negative
    /// before it, so a drag keeps the edge under the grip. A pane divider
    /// reports the window position instead: only it knows where its split is.
    Grab(Pixels),
}

/// What the handle shows and reports.
pub struct SidebarHandle {
    /// The width on screen now, for the accessible value.
    pub width: Pixels,
    /// The sidebar is closed: the handle reports no width, only that it is
    /// collapsed.
    pub collapsed: bool,
    /// A drag is in progress: the line stays drawn.
    pub dragging: bool,
}

impl SidebarHandle {
    /// The width the accessibility tree reports; none while closed.
    pub fn accessible_value(&self) -> Option<Pixels> {
        (!self.collapsed).then_some(self.width)
    }
}

/// The localized strings of the handle, the rail control and the live region.
/// Built once and again when the language changes, so a frame allocates none.
#[derive(Clone)]
pub struct SidebarLabels {
    resize: SharedString,
    resize_panel: SharedString,
    show: SharedString,
    hide: SharedString,
    announce_shown: SharedString,
    announce_hidden: SharedString,
}

impl SidebarLabels {
    pub fn new(cx: &App) -> Self {
        let l = i18n::gpui::localizer(cx);
        Self {
            resize: t!(l, "sidebar-resize-label").into_owned().into(),
            resize_panel: t!(l, "panel-resize-label").into_owned().into(),
            show: t!(l, "sidebar-show").into_owned().into(),
            hide: t!(l, "sidebar-hide").into_owned().into(),
            announce_shown: t!(l, "sidebar-announce-shown").into_owned().into(),
            announce_hidden: t!(l, "sidebar-announce-hidden").into_owned().into(),
        }
    }
}

/// Width of the strip that takes the pointer, centred on the border.
pub const HIT_WIDTH: Pixels = metrics::SPACE_4;

/// Where the handle's left edge goes for a border at `border_x`.
pub fn handle_left(border_x: Pixels) -> Pixels {
    border_x - HIT_WIDTH / 2.0
}

/// Empty ghost for the drag: the handle itself moves the sidebar edge.
pub(crate) struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The handle: an absolutely positioned strip the host places at
/// [`handle_left`] over the sidebar's right edge (as the last child of the
/// relative columns row, so nothing paints over it). A splitter for screen
/// readers, a tab stop with the focus ring, arrows and Home/End resize it,
/// a double click resets it.
pub fn sidebar_handle(
    state: &SidebarHandle,
    labels: &SidebarLabels,
    left: Pixels,
    cx: &App,
    on_action: impl Fn(HandleAction, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    edge_handle(
        Edge {
            selector: HANDLE_SELECTOR,
            label: labels.resize.clone(),
            expanded: Some(!state.collapsed),
            value: state.accessible_value().map(f64::from),
            range: (
                f64::from(metrics::LAYOUT_SIDEBAR_MIN),
                f64::from(metrics::LAYOUT_SIDEBAR_MAX),
            ),
            dragging: state.dragging,
            drag: SidebarEdgeDrag,
            axis: Axis::Horizontal,
            line: left + HIT_WIDTH / 2.0,
            enter_resets: false,
        },
        cx,
        on_action,
    )
    .left(left)
}

/// The same splitter on the side panel's left edge. `width` is what is on
/// screen. [`HandleAction::Step`] counts arrow presses to the right, so a
/// positive step narrows this panel.
pub fn panel_handle(
    width: Pixels,
    dragging: bool,
    labels: &SidebarLabels,
    left: Pixels,
    cx: &App,
    on_action: impl Fn(HandleAction, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    edge_handle(
        Edge {
            selector: PANEL_HANDLE_SELECTOR,
            label: labels.resize_panel.clone(),
            expanded: None,
            value: Some(f64::from(width)),
            range: (
                f64::from(metrics::LAYOUT_DETAIL_PANEL_MIN),
                f64::from(metrics::LAYOUT_DETAIL_PANEL_MAX),
            ),
            dragging,
            drag: PanelEdgeDrag,
            axis: Axis::Horizontal,
            line: left + HIT_WIDTH / 2.0,
            enter_resets: false,
        },
        cx,
        on_action,
    )
    .left(left)
}

/// Debug selectors of the pane dividers, by their index: four panes have at
/// most three.
pub const DIVIDER_SELECTORS: [&str; 3] = ["pane-divider-0", "pane-divider-1", "pane-divider-2"];

/// Payload of a drag that started on pane divider `.0`.
pub struct PaneDividerDrag(pub u32);

/// What one pane divider shows.
pub struct PaneDivider {
    /// Which one, at most `DIVIDER_SELECTORS.len() - 1`.
    pub index: u32,
    /// The way it moves: horizontally between panes side by side.
    pub axis: Axis,
    /// The share of the first pane, and the least and most it gets.
    pub share: f32,
    pub range: (f32, f32),
    /// A drag is in progress: the line stays drawn.
    pub dragging: bool,
}

/// The same splitter between two panes. The host places it last in the
/// relative box that holds both; it sits on the line between them. Arrows along
/// its axis step it, Home and End go to the limits, Enter or a double click
/// reset it. Its value is the first pane's share in percent.
pub fn pane_divider(
    state: &PaneDivider,
    label: SharedString,
    cx: &App,
    on_action: impl Fn(HandleAction, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let percent = |share: f32| f64::from((share * 100.0).round());
    let handle = edge_handle(
        Edge {
            selector: DIVIDER_SELECTORS[state.index as usize % DIVIDER_SELECTORS.len()],
            label,
            expanded: None,
            value: Some(percent(state.share)),
            range: (percent(state.range.0), percent(state.range.1)),
            dragging: state.dragging,
            drag: PaneDividerDrag(state.index),
            axis: state.axis,
            line: metrics::SPACE_0,
            enter_resets: true,
        },
        cx,
        on_action,
    )
    // The panes under it must not take the press and the focus with it.
    .occlude();
    match state.axis {
        Axis::Horizontal => handle.left(relative(state.share)).ml(-HIT_WIDTH / 2.0),
        Axis::Vertical => handle.top(relative(state.share)).mt(-HIT_WIDTH / 2.0),
    }
}

/// What one draggable edge shows and reports.
struct Edge<D> {
    selector: &'static str,
    label: SharedString,
    expanded: Option<bool>,
    value: Option<f64>,
    range: (f64, f64),
    dragging: bool,
    drag: D,
    /// The way it moves: the line stands across it.
    axis: Axis,
    /// The window coordinate [`HandleAction::Grab`] counts from.
    line: Pixels,
    enter_resets: bool,
}

/// The strip, sized and styled; the caller places it along `axis`.
fn edge_handle<D: 'static>(
    edge: Edge<D>,
    cx: &App,
    on_action: impl Fn(HandleAction, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let theme = cx.theme();
    let colors = theme.colors();
    let line = colors.border_focused;
    let on_action = std::rc::Rc::new(on_action);
    let on_click = on_action.clone();
    let on_down = on_action.clone();
    let (selector, dragging, drag) = (edge.selector, edge.dragging, edge.drag);
    let (axis, origin, enter_resets) = (edge.axis, edge.line, edge.enter_resets);
    let across = axis == Axis::Horizontal;
    let (min, max) = edge.range;
    div()
        .id(selector)
        .debug_selector(move || selector.into())
        .group(selector)
        .role(gpui::Role::Splitter)
        .aria_label(edge.label)
        .aria_orientation(if across {
            gpui::accesskit::Orientation::Vertical
        } else {
            gpui::accesskit::Orientation::Horizontal
        })
        .when_some(edge.expanded, |d, open| d.aria_expanded(open))
        // Closed, there is no width to report (a value under the minimum).
        .when_some(edge.value, |d, value| {
            d.aria_numeric_value(value)
                .aria_min_numeric_value(min)
                .aria_max_numeric_value(max)
        })
        .absolute()
        .flex()
        .justify_center()
        .map(|d| {
            if across {
                d.top_0().bottom_0().w(HIT_WIDTH).cursor_col_resize()
            } else {
                d.left_0()
                    .right_0()
                    .h(HIT_WIDTH)
                    .flex_col()
                    .cursor_row_resize()
            }
        })
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .child(
            div()
                .map(|d| {
                    if across {
                        d.h_full().w(metrics::SPACE_1)
                    } else {
                        d.w_full().h(metrics::SPACE_1)
                    }
                })
                .when(dragging, |d| d.bg(line))
                .group_hover(selector, move |s| s.bg(line)),
        )
        .on_mouse_down(gpui::MouseButton::Left, move |ev, window, cx| {
            let at = if across { ev.position.x } else { ev.position.y };
            on_down(HandleAction::Grab(at - origin), window, cx);
        })
        .on_drag(drag, |_, _, _, cx| cx.new(|_| NoGhost))
        .on_click(move |ev, window, cx| {
            if ev.click_count() >= 2 {
                on_click(HandleAction::Reset, window, cx);
            }
        })
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            let k = &ev.keystroke;
            if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                return;
            }
            let action = match k.key.as_str() {
                "left" if across => HandleAction::Step(-1),
                "right" if across => HandleAction::Step(1),
                "up" if !across => HandleAction::Step(-1),
                "down" if !across => HandleAction::Step(1),
                "home" => HandleAction::Min,
                "end" => HandleAction::Max,
                "enter" if enter_resets => HandleAction::Reset,
                _ => return,
            };
            on_action(action, window, cx);
            cx.stop_propagation();
        })
}

/// The rail's control that closes or reopens the sidebar. `shown` is the
/// sidebar's state now; the label names what activating does.
pub fn sidebar_toggle(
    shown: bool,
    labels: &SidebarLabels,
    cx: &App,
    on_toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let label = (if shown { &labels.hide } else { &labels.show }).clone();
    crate::controls::on_activate_app(
        div()
            .id("sidebar-toggle")
            .debug_selector(|| TOGGLE_SELECTOR.into())
            .flex_none()
            .size(metrics::SPACE_10)
            .flex()
            .items_center()
            .justify_center()
            .rounded(metrics::radius_lg())
            .cursor_pointer()
            .hover(|h| h.bg(tokens.sidebar_hover))
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .aria_expanded(shown)
            .tooltip(crate::reactions::tooltip_shared(label.clone()))
            .child(
                Icon::new(IconName::Sidebar)
                    .size(metrics::ICON_SIZE_XL)
                    .color(tokens.sidebar_muted),
            )
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(theme.colors())),
        on_toggle,
    )
}

/// The polite live region for the sidebar: empty until the sidebar closes or
/// opens, then it says which. Zero-looking, but in the accessibility tree.
pub fn sidebar_announcement(shown_now: Option<bool>, labels: &SidebarLabels) -> Stateful<Div> {
    let text: SharedString = match shown_now {
        None => "".into(),
        Some(true) => labels.announce_shown.clone(),
        Some(false) => labels.announce_hidden.clone(),
    };
    div()
        .id("sidebar-announcement")
        .debug_selector(|| "sidebar-announcement".into())
        .role(gpui::Role::Status)
        .aria_label(text)
        .a11y_synthetic_children(crate::a11y::polite_live_region)
        .absolute()
        .size(px(1.0))
        .overflow_hidden()
}
