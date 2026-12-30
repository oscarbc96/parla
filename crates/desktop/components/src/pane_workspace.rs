//! The workspace a pane header names while the window holds panes of two or
//! more workspaces (`docs/design/split-panes.md`). A header drawn by the root
//! view takes the name as data; a view that draws its own header (a screen, a
//! thread) asks for it here, by its entity.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, EntityId, Global, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, div,
};
use themes::ActiveTheme as _;
use themes::metrics as m;

/// How much more the workspace's name gives up than the title beside it, so
/// that the title loses nothing to it.
const GIVES_WAY: f32 = 1_000_000.0;

#[derive(Default)]
struct Named(HashMap<EntityId, SharedString>);

impl Global for Named {}

/// Says which workspace the header of `view` names (`None`: none) and repaints
/// it when that changed.
pub fn set(view: EntityId, workspace: Option<SharedString>, cx: &mut App) {
    if name(view, cx) == workspace {
        return;
    }
    let named = &mut cx.default_global::<Named>().0;
    match workspace {
        Some(workspace) => named.insert(view, workspace),
        None => named.remove(&view),
    };
    cx.notify(view);
}

/// The workspace the header of `view` names.
pub fn name(view: EntityId, cx: &App) -> Option<SharedString> {
    cx.try_global::<Named>()?.0.get(&view).cloned()
}

/// How many headers have been told a workspace.
pub fn count(cx: &App) -> usize {
    cx.try_global::<Named>().map_or(0, |n| n.0.len())
}

/// The workspace's name as a header draws it, muted, after a title in a row
/// with a gap of `SPACE_3`. It takes only room the title does not need, down
/// to none: the box cancels the row's gap and holds its own, and a name with
/// less than a few letters of room wraps below the box, which clips it. A
/// flat copy of the name gives the box its natural width, which the wrapping
/// row (its text starts from nothing) does not.
pub(crate) fn mark(workspace: SharedString, cx: &App) -> Div {
    let selector = workspace.clone();
    let boxed = workspace.clone();
    let text = || {
        div()
            .whitespace_nowrap()
            .text_size(m::font_size_sm())
            .font_weight(m::font_weight_regular())
    };
    let gap = || div().flex_none().w(m::SPACE_3);
    let shown = div()
        .flex()
        .flex_wrap()
        .h(m::SPACE_7)
        .overflow_hidden()
        .child(gap().h(m::SPACE_7))
        .child(
            text()
                .debug_selector(move || format!("pane-workspace-{selector}"))
                .flex_grow_1()
                .flex_basis(m::SPACE_0)
                .min_w(m::SPACE_11)
                .h(m::SPACE_7)
                .line_height(m::SPACE_7)
                .overflow_hidden()
                .text_ellipsis()
                .text_color(cx.theme().colors().text_muted)
                .child(workspace.clone()),
        );
    let natural = div()
        .flex()
        .h(m::SPACE_0)
        .overflow_hidden()
        .child(gap())
        .child(text().min_w(m::SPACE_11).child(workspace));
    div()
        .debug_selector(move || format!("pane-workspace-box-{boxed}"))
        .flex()
        .flex_col()
        .min_w_0()
        .h(m::SPACE_7)
        .overflow_hidden()
        .ml(-m::SPACE_3)
        .map(|mut d| {
            d.style().flex_shrink = Some(GIVES_WAY);
            d
        })
        .child(shown)
        .child(natural)
}

/// A header's `title` with the name of its `workspace` after it; the title
/// alone, untouched, without one.
pub(crate) fn titled(title: Div, workspace: Option<SharedString>, cx: &App) -> AnyElement {
    let Some(workspace) = workspace else {
        return title.into_any_element();
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(m::SPACE_3)
        .child(title.flex_initial().min_w_0())
        .child(mark(workspace, cx))
        .into_any_element()
}
