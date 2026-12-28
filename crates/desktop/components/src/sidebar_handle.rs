//! The sidebar's resize handle, the rail's show/hide control and the live
//! region that tells screen readers the sidebar closed or opened. Presentation
//! only: the host owns the [`crate::sidebar_resize::SidebarWidth`] model and
//! feeds it the drag, the keys and the double click reported here.

use gpui::{
    App, Div, InteractiveElement, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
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
    /// The pointer went down this far right of the sidebar's edge (negative:
    /// left of it), so a drag keeps the edge under the grip.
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
struct NoGhost;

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
            value: state.accessible_value(),
            range: (metrics::LAYOUT_SIDEBAR_MIN, metrics::LAYOUT_SIDEBAR_MAX),
            dragging: state.dragging,
            drag: || SidebarEdgeDrag,
        },
        left,
        cx,
        on_action,
    )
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
            value: Some(width),
            range: (
                metrics::LAYOUT_DETAIL_PANEL_MIN,
                metrics::LAYOUT_DETAIL_PANEL_MAX,
            ),
            dragging,
            drag: || PanelEdgeDrag,
        },
        left,
        cx,
        on_action,
    )
}

/// What one draggable edge shows and reports.
struct Edge<D> {
    selector: &'static str,
    label: SharedString,
    expanded: Option<bool>,
    value: Option<Pixels>,
    range: (Pixels, Pixels),
    dragging: bool,
    drag: fn() -> D,
}

fn edge_handle<D: 'static>(
    edge: Edge<D>,
    left: Pixels,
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
    let (min, max) = edge.range;
    div()
        .id(selector)
        .debug_selector(move || selector.into())
        .group(selector)
        .role(gpui::Role::Splitter)
        .aria_label(edge.label)
        .aria_orientation(gpui::accesskit::Orientation::Vertical)
        .when_some(edge.expanded, |d, open| d.aria_expanded(open))
        // Closed, there is no width to report (a value under the minimum).
        .when_some(edge.value, |d, width| {
            d.aria_numeric_value(f64::from(width))
                .aria_min_numeric_value(f64::from(min))
                .aria_max_numeric_value(f64::from(max))
        })
        .absolute()
        .top_0()
        .bottom_0()
        .left(left)
        .w(HIT_WIDTH)
        .flex()
        .justify_center()
        .cursor_col_resize()
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(colors))
        .child(
            div()
                .h_full()
                .w(metrics::SPACE_1)
                .when(dragging, |d| d.bg(line))
                .group_hover(selector, move |s| s.bg(line)),
        )
        .on_mouse_down(gpui::MouseButton::Left, move |ev, window, cx| {
            let edge = left + HIT_WIDTH / 2.0;
            on_down(HandleAction::Grab(ev.position.x - edge), window, cx);
        })
        .on_drag(drag(), |_, _, _, cx| cx.new(|_| NoGhost))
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
                "left" => HandleAction::Step(-1),
                "right" => HandleAction::Step(1),
                "home" => HandleAction::Min,
                "end" => HandleAction::Max,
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
