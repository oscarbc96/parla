//! Parla's dialogs on top of the GPUI Base modal host.
//!
//! Base owns the modal layer, focus trap, Escape and backdrop behaviour. This
//! wrapper supplies the Parla surface, title and description, and keeps Tab
//! cycling inside the dialog even when the window root is ours rather than
//! Base's `Root`.

use std::rc::Rc;

use gpui::{
    AnyElement, App, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Pixels, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// The dialog's accent role: a normal dialog or an alert.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogKind {
    #[default]
    Dialog,
    Alert,
}

const CONTEXT: &str = "ParlaDialog";

type CloseHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A modal dialog with a Parla surface and a focus trap.
#[derive(IntoElement)]
pub struct Dialog {
    focus: FocusHandle,
    kind: DialogKind,
    open: bool,
    title: Option<SharedString>,
    description: Option<SharedString>,
    label: Option<SharedString>,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
    width: Pixels,
    on_close: Option<CloseHandler>,
}

impl Dialog {
    pub fn new(cx: &mut App) -> Self {
        Self {
            focus: cx.focus_handle(),
            kind: DialogKind::Dialog,
            open: true,
            title: None,
            description: None,
            label: None,
            body: None,
            footer: None,
            width: metrics::LAYOUT_DIALOG_MD,
            on_close: None,
        }
    }

    /// An alert dialog: the alert role, and a backdrop press does not close it.
    pub fn alert(mut self) -> Self {
        self.kind = DialogKind::Alert;
        self
    }

    pub fn kind(mut self, kind: DialogKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// The accessible name, when it differs from the visible title.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn body(mut self, body: impl IntoElement + 'static) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    pub fn footer(mut self, footer: impl IntoElement + 'static) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    /// Runs after the dialog closes (Escape, backdrop or a confirm action).
    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    /// The surface's focus handle, for a caller that focuses it directly.
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let tokens = parla_tokens(cx.theme());
        let label = self.label.clone().or_else(|| self.title.clone());
        let focus = self.focus.clone();
        let next_focus = focus.clone();
        let previous_focus = focus.clone();
        // Never wider or taller than the window (less a margin): a small
        // window scrolls the body and keeps the footer in view.
        let room = window.viewport_size();
        let margin = metrics::SPACE_8 * 2.0;
        let surface = div()
            .id("parla-dialog")
            // The surface sits over the backdrop, whose press dismisses the
            // dialog: keep presses on the surface from falling through to it.
            .occlude()
            .key_context(CONTEXT)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key != "tab"
                    || event.is_held
                    || key.modifiers.platform
                    || key.modifiers.control
                    || key.modifiers.alt
                {
                    return;
                }
                if key.modifiers.shift {
                    cycle_focus(window, cx, &previous_focus, false);
                } else {
                    cycle_focus(window, cx, &next_focus, true);
                }
                cx.stop_propagation();
            })
            .flex()
            .flex_col()
            .w(self.width)
            .max_w((room.width - margin).max(metrics::SPACE_8))
            .max_h((room.height - margin).max(metrics::SPACE_8))
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .border_1()
            .border_color(colors.border)
            .rounded(metrics::RADIUS_LG)
            .p(metrics::SPACE_8)
            .gap(metrics::SPACE_5)
            .when_some(self.title, |this, title| {
                this.child(
                    div()
                        .text_size(metrics::FONT_SIZE_XL)
                        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                        .child(title),
                )
            })
            .when_some(self.description, |this, description| {
                this.child(
                    div()
                        .text_size(metrics::FONT_SIZE_SM)
                        .text_color(colors.text_muted)
                        .child(description),
                )
            })
            .children(self.body.map(|body| {
                div()
                    .id("parla-dialog-body")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body)
            }))
            .children(self.footer);

        let backdrop = div()
            .absolute()
            .size_full()
            .bg(tokens.bg_overlay)
            .into_any_element();
        let surface = surface.into_any_element();
        let close = self.on_close.clone();
        let alert_close = self.on_close;
        match self.kind {
            DialogKind::Dialog => {
                let dialog = gpui_base::Dialog::new(cx)
                    .open(self.open)
                    .focus_handle(self.focus)
                    .backdrop(backdrop)
                    .popup(surface)
                    .on_close(move |_, window, cx| {
                        if let Some(handler) = &close {
                            handler(window, cx);
                        }
                    });
                let dialog = match label {
                    Some(label) => dialog.accessibility_label(label),
                    None => dialog,
                };
                dialog.into_any_element()
            }
            DialogKind::Alert => gpui_base::AlertDialog::new(cx)
                .open(self.open)
                .focus_handle(self.focus)
                .backdrop(backdrop)
                .popup(surface)
                .on_close(move |_, window, cx| {
                    if let Some(handler) = &alert_close {
                        handler(window, cx);
                    }
                })
                .into_any_element(),
        }
    }
}

/// Makes Enter on a control inside a dialog activate that control: the dialog
/// binds Enter to its confirm action (it closes), which would otherwise take the
/// key before the control sees it. Use it on a control that is not the
/// dialog's confirm button; Space needs nothing, the dialog does not bind it.
pub fn enter_activates<E: gpui::InteractiveElement>(
    el: E,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> E {
    el.on_action(move |_: &gpui_base::actions::Confirm, window, cx| f(window, cx))
}

/// Moves focus one stop and keeps it inside `container`: Base's Root does this
/// for its own root, and a Parla window root is not Base's.
fn cycle_focus(window: &mut Window, cx: &mut App, container: &FocusHandle, forward: bool) {
    let mut visited: Vec<Option<FocusHandle>> = Vec::new();
    loop {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        if container.contains_focused(window, cx) {
            return;
        }
        let focused = window.focused(cx);
        if visited.contains(&focused) {
            // No reachable tab stop inside the trap: its own handle is safe.
            container.focus(window, cx);
            return;
        }
        visited.push(focused);
    }
}
