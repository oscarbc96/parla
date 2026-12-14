//! A person's custom status emoji beside their name (sidebar direct messages,
//! People cards, `@` suggestions). Hovering the glyph shows the status text.
//! Unicode glyphs only; a status without one shows nothing.

use gpui::{
    Hsla, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, div,
};

use domain::{Status, UserId, WorkspaceState};

/// What the mark draws, built when rows are built (no per-frame allocation).
#[derive(Clone, Debug, PartialEq)]
pub struct StatusMark {
    pub glyph: SharedString,
    /// The status text, `None` when blank (no tooltip then).
    pub text: Option<SharedString>,
    /// Unix seconds the status ends at.
    pub expires: Option<i64>,
}

impl StatusMark {
    /// The mark of `s`; `None` when it has no unicode glyph.
    pub fn new(s: Option<&Status>) -> Option<Self> {
        let s = s?;
        let glyph = s.emoji.as_ref()?.unicode.clone()?;
        let text = s.text.trim();
        Some(Self {
            glyph: SharedString::from(glyph.to_string()),
            text: (!text.is_empty()).then(|| SharedString::from(text.to_string())),
            expires: s.expires,
        })
    }

    /// The mark of `u`'s current status in `state`: member first, then profile.
    pub fn of_user(state: &WorkspaceState, u: &UserId) -> Option<Self> {
        Self::new(user_status(state, u))
    }

    /// Not expired at `now` (unix seconds).
    pub fn visible(&self, now: i64) -> bool {
        self.expires.is_none_or(|e| e > now)
    }

    /// The accessible label: the status text, or the glyph without one.
    pub fn label(&self) -> SharedString {
        self.text.clone().unwrap_or_else(|| self.glyph.clone())
    }
}

/// `u`'s status: the member's, else the loaded profile's.
pub fn user_status<'a>(state: &'a WorkspaceState, u: &UserId) -> Option<&'a Status> {
    state
        .members
        .get(u)
        .and_then(|m| m.status.as_ref())
        .or_else(|| state.profiles.get(u).and_then(|p| p.status.as_ref()))
}

/// The earliest expiry among `marks`, in unix seconds.
pub fn earliest_expiry<'a>(marks: impl Iterator<Item = &'a StatusMark>, now: i64) -> Option<i64> {
    marks
        .filter(|m| m.visible(now))
        .filter_map(|m| m.expires)
        .min()
}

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
        .text_size(themes::metrics::FONT_SIZE_SM)
        .text_color(color)
        .role(gpui::Role::Image)
        .aria_label(mark.label())
        .child(mark.glyph.clone());
    match &mark.text {
        Some(t) => el.tooltip(crate::reactions::tooltip_shared(t.clone())),
        None => el,
    }
}
