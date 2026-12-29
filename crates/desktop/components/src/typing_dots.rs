//! The three dots of the "is typing" line: they brighten in turn, left to
//! right, while the line is drawn.
//!
//! This is a view of its own, so each animation frame repaints only these
//! three dots and never the composer around them. It is decorative: no role,
//! no label, nothing in the accessibility tree (the line carries the text).
//! Under reduced motion or a frozen harness the dots are still (full, 0.6 and
//! 0.3 opacity) and no animation element exists, so no frame is scheduled.

use gpui::{
    Animation, AnimationExt as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Window, div,
};
use themes::{ActiveTheme as _, metrics};

/// Steps in one pulse cycle.
const STEPS: usize = 12;
/// Opacity of a dot at rest, unless the theme sets `typing-rest`.
const REST: f32 = 0.3;

/// The animated dots.
pub struct TypingDots {
    #[cfg(feature = "test-support")]
    renders: std::cell::Cell<usize>,
}

impl TypingDots {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "test-support")]
            renders: std::cell::Cell::new(0),
        }
    }

    /// How many times this view has rendered (tests only).
    #[cfg(feature = "test-support")]
    pub fn renders(&self) -> usize {
        self.renders.get()
    }
}

impl Default for TypingDots {
    fn default() -> Self {
        Self::new()
    }
}

/// Opacity of dot `index` (of three) at cycle position `t` in `0..1`: the
/// light travels left to right, and a dot fades over `fade` of the cycle down
/// to `rest`.
fn opacity(index: usize, t: f32, rest: f32, fade: f32) -> f32 {
    let age = (t - index as f32 / 3.0).rem_euclid(1.0);
    rest + (1.0 - rest) * (1.0 - age / fade).clamp(0.0, 1.0)
}

fn dots(color: gpui::Hsla, opacities: [f32; 3]) -> gpui::Div {
    let dot = |opacity: f32| {
        div()
            .size(metrics::SPACE_2)
            .rounded(metrics::radius_full())
            .bg(color)
            .opacity(opacity)
    };
    div()
        .debug_selector(|| "typing-dots".into())
        .flex()
        .gap(metrics::SPACE_1)
        .child(dot(opacities[0]))
        .child(dot(opacities[1]))
        .child(dot(opacities[2]))
}

impl Render for TypingDots {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "test-support")]
        self.renders.set(self.renders.get() + 1);
        let color = themes::parla_tokens(cx.theme()).text_subtle;
        let rest = cx.theme().colors().opacity.typing_rest.unwrap_or(REST);
        // The three dots of the Main board at rest: full, 0.6 and 0.3.
        let still = [1.0, (2.0 * rest).min(1.0), rest];
        if crate::motion::still(cx) {
            return dots(color, still).into_any_element();
        }
        let fade = metrics::typing_fade();
        dots(color, still)
            .with_animation(
                "typing-dots-pulse",
                Animation::new(metrics::duration_typing_pulse())
                    .repeat()
                    .with_steps(STEPS),
                move |_, t| dots(color, [0, 1, 2].map(|i| opacity(i, t, rest, fade))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_travels_left_to_right() {
        assert!((opacity(0, 0.0, REST, metrics::TYPING_FADE) - 1.0).abs() < 1e-6);
        assert!((opacity(1, 1.0 / 3.0, REST, metrics::TYPING_FADE) - 1.0).abs() < 1e-6);
        assert!((opacity(2, 2.0 / 3.0, REST, metrics::TYPING_FADE) - 1.0).abs() < 1e-6);
        assert!(
            opacity(1, 0.0, REST, metrics::TYPING_FADE) < 0.35,
            "dot 1 is at rest while dot 0 peaks"
        );
    }
}
