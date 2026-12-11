//! A thin vertical handle between two panes: drag it, or press Left and Right
//! when it has focus, to move the divider. It owns no width; the caller turns
//! each delta into its own state (and clamps it, see `tree_filter::clamp_pane`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, Render, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use themes::{ActiveTheme as _, metrics};

use crate::controls;

type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Moves the divider by this much to the right (negative: to the left).
type OnDelta = Rc<dyn Fn(gpui::Pixels, &mut Window, &mut App)>;

/// What a drag of the handle carries; it has no preview. `id` names the
/// handle, so another handle's drag is ignored. The pointer's last x is kept
/// here, so a step is measured from the drag itself and not from where the
/// handle was last laid out.
struct ResizeDrag {
    id: SharedString,
    /// Where in the handle the pointer took hold.
    grab: Rc<Cell<Pixels>>,
    last: Rc<Cell<Option<Pixels>>>,
}

struct NoPreview;

impl Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(IntoElement)]
pub struct ResizeHandle {
    id: SharedString,
    label: SharedString,
    on_drag: OnDelta,
    on_reset: Option<Callback>,
    /// The width now and its bounds, for assistive technology.
    value: Option<(Pixels, Pixels, Pixels)>,
}

impl ResizeHandle {
    /// `label` is the accessible name (the localised "resize panel").
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on_drag: impl Fn(gpui::Pixels, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on_drag: Rc::new(on_drag),
            on_reset: None,
            value: None,
        }
    }

    /// The current, smallest and largest width, announced as the splitter's
    /// value.
    pub fn value(mut self, now: Pixels, min: Pixels, max: Pixels) -> Self {
        self.value = Some((now, min, max));
        self
    }

    /// A double click, or Home, puts the pane back to its default width.
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let hover: Hsla = colors.element_hover;
        let (on_drag, on_key) = (self.on_drag.clone(), self.on_drag.clone());
        let (on_reset, on_home) = (self.on_reset.clone(), self.on_reset);
        let sel = format!("{}-resize", self.id);
        let group = SharedString::from(format!("{}-group", self.id));
        let drag = ResizeDrag {
            id: self.id.clone(),
            grab: Rc::new(Cell::new(gpui::px(0.0))),
            last: Rc::new(Cell::new(None)),
        };
        let (grab, last, mine) = (drag.grab.clone(), drag.last.clone(), self.id.clone());
        // The bar shows the state: strong on hover, the focus colour while
        // dragged.
        let (strong, active) = (colors.border_strong, colors.border_focused);
        let bar: Div = div()
            .h_full()
            .w(metrics::SPACE_1)
            .bg(colors.border)
            .group_hover(group.clone(), move |d| d.bg(strong))
            .group_drag_over::<ResizeDrag>(group.clone(), move |d| d.bg(active));
        div()
            .id(self.id)
            .group(group)
            .debug_selector(move || sel.clone())
            .flex()
            .flex_none()
            .justify_center()
            .self_stretch()
            .w(metrics::SPACE_4)
            .cursor_col_resize()
            .tab_stop(true)
            .focusable()
            .focus_visible(controls::focus_style(&colors))
            .hover(move |d| d.bg(hover))
            .role(Role::Splitter)
            .aria_label(self.label)
            .aria_orientation(gpui::accesskit::Orientation::Vertical)
            .when_some(self.value, |d, (now, min, max)| {
                d.aria_numeric_value(f64::from(now.as_f32()))
                    .aria_min_numeric_value(f64::from(min.as_f32()))
                    .aria_max_numeric_value(f64::from(max.as_f32()))
            })
            .child(bar)
            .on_drag(drag, move |d, offset, _, cx| {
                d.grab.set(offset.x);
                d.last.set(None);
                cx.new(|_| NoPreview)
            })
            // A step is the pointer's move since the previous event of this
            // drag; the first one starts where the pointer took hold.
            .on_drag_move::<ResizeDrag>(move |ev, window, cx| {
                if ev.drag(cx).id != mine {
                    return;
                }
                let x = ev.event.position.x;
                let from = last.get().unwrap_or(ev.bounds.origin.x + grab.get());
                last.set(Some(x));
                if x != from {
                    on_drag(x - from, window, cx);
                }
            })
            .when_some(on_reset, |d, reset| {
                d.on_click(move |ev, window, cx| {
                    if ev.click_count() >= 2 {
                        reset(window, cx);
                    }
                })
            })
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                    return;
                }
                match k.key.as_str() {
                    "left" => on_key(-metrics::SPACE_6, window, cx),
                    "right" => on_key(metrics::SPACE_6, window, cx),
                    "home" => match &on_home {
                        Some(reset) => reset(window, cx),
                        None => return,
                    },
                    _ => return,
                }
                cx.stop_propagation();
            })
    }
}
