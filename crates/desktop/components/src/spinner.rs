//! The loading spinner: one animated glyph for everywhere Parla waits for a
//! plugin or a provider (the plugin panel, link previews, the GIF picker, a
//! plugin view's `spinner` node).
//!
//! It appears only after [`metrics::DURATION_SPINNER_DELAY`], so a fast load
//! never flashes one: until then it is an empty box of the same size, so the
//! layout does not jump. The delay is one timer owned by the element's state,
//! which is dropped with the element: a spinner that is gone leaves no timer
//! and no animation frames behind. The turn runs in twelve steps a second, so
//! it repaints only on a step; under reduced motion it is a still glyph. A
//! screen reader hears the fixed label once, when the glyph appears.

use gpui::{
    Animation, AnimationExt as _, App, Context, ElementId, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Radians, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div,
};
use themes::{ActiveTheme as _, metrics};

use crate::icon::{Icon, IconName};

/// Steps in one turn of the glyph.
const STEPS: usize = 12;

/// An animated loading indicator, drawn once the delay has passed.
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    label: SharedString,
    size: Pixels,
    color: Option<Hsla>,
    /// Announced as its own progress indicator (the default).
    announced: bool,
}

impl Spinner {
    /// What the spinner is to assistive technology.
    pub const ROLE: Role = Role::ProgressIndicator;

    /// A spinner of `size` (one of `themes::metrics::ICON_SIZE_*`) announced
    /// as `label`, a localised string that does not change while it spins.
    /// `id` must be unique among the siblings that can show at once.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>, size: Pixels) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            size,
            color: None,
            announced: true,
        }
    }

    /// Draws the glyph in `color` (a theme colour) instead of muted text.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Drawn only: for a spinner inside a control that already tells a
    /// screen reader it is busy (a status row, a busy button), so "Loading"
    /// is not announced twice.
    pub fn decorative(mut self) -> Self {
        self.announced = false;
        self
    }

    /// Whether a screen reader hears this spinner as its own node.
    pub fn is_announced(&self) -> bool {
        self.announced
    }

    /// The label a screen reader announces.
    pub fn label(&self) -> &SharedString {
        &self.label
    }
}

/// Whether the delay has passed, and the timer that ends it.
struct Delay {
    shown: bool,
    _timer: Task<()>,
}

impl Delay {
    fn start(cx: &mut Context<Self>) -> Self {
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(metrics::DURATION_SPINNER_DELAY)
                .await;
            this.update(cx, |this, cx| {
                this.shown = true;
                cx.notify();
            })
            .ok();
        });
        Self {
            shown: false,
            _timer: timer,
        }
    }
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let delay = window.use_keyed_state((self.id.clone(), "spinner-delay"), cx, |_, cx| {
            Delay::start(cx)
        });
        let shown = delay.read(cx).shown;
        let color = self.color.unwrap_or(cx.theme().colors().text_muted);
        let size = self.size;
        let root = div()
            .id(self.id.clone())
            .debug_selector(|| "spinner".into())
            .flex_none()
            .size(size);
        if !shown {
            return root.into_any_element();
        }
        let icon = Icon::new(IconName::Loader).size(size).color(color);
        // Parla's motion setting (the OS's reduce motion, or a frozen
        // harness) draws a still glyph and schedules no frames.
        let glyph = if crate::motion(cx) == crate::Motion::Frozen || cx.reduce_motion() {
            icon.into_any_element()
        } else {
            icon.with_animation(
                (self.id, "spinner-turn"),
                Animation::new(metrics::DURATION_SPINNER_TURN)
                    .repeat()
                    .with_steps(STEPS),
                |icon, turn| icon.rotate(Radians(turn * std::f32::consts::TAU)),
            )
            .into_any_element()
        };
        let root = if self.announced {
            root.role(Self::ROLE).aria_label(self.label)
        } else {
            root
        };
        root.child(div().debug_selector(|| "spinner-glyph".into()).child(glyph))
            .into_any_element()
    }
}
