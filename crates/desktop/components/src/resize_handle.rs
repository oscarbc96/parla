//! A thin vertical handle between two panes: drag it, or press Left and Right
//! when it has focus, to move the divider. It owns no width; the caller turns
//! each delta into its own state (and clamps it, see `tree_filter::clamp_pane`).

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use themes::{ActiveTheme as _, metrics};

use crate::controls;

type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Moves the divider by this much to the right (negative: to the left).
type OnDelta = Rc<dyn Fn(gpui::Pixels, &mut Window, &mut App)>;

/// What a drag of the handle carries; it has no preview.
struct ResizeDrag;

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
        }
    }

    /// A double click puts the pane back to its default width.
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let hover: Hsla = colors.element_hover;
        let (on_drag, on_key, on_reset) =
            (self.on_drag.clone(), self.on_drag.clone(), self.on_reset);
        let sel = format!("{}-resize", self.id);
        let bar: Div = div().h_full().w(metrics::SPACE_1).bg(colors.border);
        div()
            .id(self.id)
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
            .child(bar)
            .on_drag(ResizeDrag, |_, _, _, cx| cx.new(|_| NoPreview))
            // The handle follows the pointer, so the distance from its centre
            // is the step since the last move.
            .on_drag_move::<ResizeDrag>(move |ev, window, cx| {
                on_drag(ev.event.position.x - ev.bounds.center().x, window, cx);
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
                let step = match k.key.as_str() {
                    "left" => -metrics::SPACE_6,
                    "right" => metrics::SPACE_6,
                    _ => return,
                };
                on_key(step, window, cx);
                cx.stop_propagation();
            })
    }
}
