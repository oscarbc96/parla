//! A blinking caret bar for the pickers, which draw their query themselves
//! instead of using a `TextInput`. It is a view of its own, so a blink tick
//! rebuilds only this one-div view and not the picker around it. State is the
//! restart time and at most one pending timer, armed while drawing; the pure
//! blink schedule is [`crate::caret::frame`].

use web_time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, Render, Styled as _,
    Subscription, Task, Window, div,
};
use themes::ActiveTheme;

use crate::{Motion, caret, motion};

/// The caret bar of a picker focused by `focus`: solid, then blinking.
pub struct CaretBar {
    focus: FocusHandle,
    /// The last input, focus or activation: the blink restarts from here.
    since: Option<Instant>,
    timer: Option<Task<()>>,
    /// The opacity of the last render.
    opacity: f32,
    renders: usize,
    /// Focus and activation, subscribed on the first render.
    subs: Vec<Subscription>,
}

impl CaretBar {
    pub fn new(focus: FocusHandle, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self {
            focus,
            since: None,
            timer: None,
            opacity: 1.0,
            renders: 0,
            subs: Vec::new(),
        })
    }

    /// Shows the bar solid and starts the blink over.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.since = Some(cx.background_executor().now());
        self.timer = None;
        cx.notify();
    }

    /// Redraws once the current draw is done (a notify while drawing
    /// schedules no frame), restarting the blink or dropping the timer.
    fn redraw_after_draw(&mut self, restart: bool, cx: &mut Context<Self>) {
        if !restart {
            self.timer = None;
            self.opacity = 1.0;
        }
        cx.spawn(async move |this, cx| {
            this.update(cx, |t, cx| {
                if restart {
                    t.restart(cx);
                } else {
                    cx.notify();
                }
            })
        })
        .detach();
    }

    #[doc(hidden)]
    pub fn opacity_for_test(&self) -> f32 {
        self.opacity
    }

    #[doc(hidden)]
    pub fn timer_armed_for_test(&self) -> bool {
        self.timer.is_some()
    }

    #[doc(hidden)]
    pub fn renders_for_test(&self) -> usize {
        self.renders
    }
}

impl Render for CaretBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        if self.subs.is_empty() {
            self.subs
                .push(cx.on_focus_in(&self.focus, window, |t, _, cx| {
                    t.redraw_after_draw(true, cx)
                }));
            self.subs.push(cx.on_blur(&self.focus, window, |t, _, cx| {
                t.redraw_after_draw(false, cx)
            }));
            self.subs
                .push(cx.observe_window_activation(window, |t, window, cx| {
                    t.redraw_after_draw(window.is_window_active(), cx)
                }));
        }
        let live = self.focus.is_focused(window)
            && window.is_window_active()
            && motion(cx) != Motion::Frozen
            && !cx.reduce_motion();
        match caret::caret_blink(cx).filter(|_| live) {
            None => {
                self.opacity = 1.0;
                self.timer = None;
            }
            Some(rate) => {
                let now = cx.background_executor().now();
                let since = *self.since.get_or_insert(now);
                let frame = caret::frame(rate, now.saturating_duration_since(since));
                self.opacity = frame.opacity;
                match frame.next {
                    None => self.timer = None,
                    Some(next) if self.timer.is_none() => {
                        self.timer = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(next).await;
                            this.update(cx, |this, cx| {
                                this.timer = None;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                    Some(_) => {}
                }
            }
        }
        let color = themes::parla_tokens(cx.theme()).signal;
        div().size_full().bg(color.opacity(self.opacity))
    }
}
