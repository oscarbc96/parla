//! One shared way to keep a line of text inside its container.
//!
//! A text node in a flex row next to icons or buttons runs past the row when
//! the text is long (a user's channel name, a translated label). Two things
//! are needed together: the node may shrink below its content width
//! (`min-width: 0`) and it clips to one line with an ellipsis. gpui's
//! `Styled::truncate` does the second only, so this module adds the first.
//! Use [`Ellipsize::ellipsize`] on a flex child, or [`truncated_label`] for a
//! plain text child. Do not use it on text meant to wrap (message bodies,
//! descriptions). Parents between the row and the text may need `min_w_0`
//! too.

use gpui::{Div, ParentElement as _, SharedString, Styled, div};

/// Let a styled element shrink and end in an ellipsis instead of overflowing.
pub trait Ellipsize: Styled + Sized {
    /// `min_w_0` plus one clipped line with a trailing ellipsis.
    fn ellipsize(self) -> Self {
        self.min_w_0().truncate()
    }
}

impl<T: Styled + Sized> Ellipsize for T {}

/// A one-line text child that shrinks with its row and ends in an ellipsis.
pub fn truncated_label(text: impl Into<SharedString>) -> Div {
    div().ellipsize().child(text.into())
}
