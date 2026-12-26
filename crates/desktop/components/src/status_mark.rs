//! A person's custom status emoji beside their name (sidebar direct messages,
//! People cards, `@` suggestions). Hovering the glyph shows the status text.
//! Unicode glyphs only; a status without one shows nothing.

use gpui::{
    Hsla, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, div,
};

pub use domain::sidebar::{StatusMark, earliest_expiry, user_status};

/// The glyph as a `flex_none` element after a name: `selector` is its debug
/// selector, the tooltip shows the text when there is one.
pub fn status_mark_element(
    id: impl Into<gpui::ElementId>,
    selector: impl FnOnce() -> String + 'static,
    mark: &StatusMark,
    color: Hsla,
) -> Stateful<gpui::Div> {
    let el = div()
        .id(id)
        .debug_selector(selector)
        .flex_none()
        .text_size(themes::metrics::font_size_sm())
        .text_color(color)
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(mark.label()))
        .child(SharedString::from(mark.glyph.clone()));
    match &mark.text {
        Some(t) => el.tooltip(crate::reactions::tooltip_shared(SharedString::from(
            t.clone(),
        ))),
        None => el,
    }
}
