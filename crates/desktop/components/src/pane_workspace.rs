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
/// that it is cut first.
const GIVES_WAY: f32 = 1000.0;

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

/// The workspace's name as a header draws it: muted, and the first thing cut.
pub(crate) fn mark(workspace: SharedString, cx: &App) -> Div {
    let selector = workspace.clone();
    div()
        .debug_selector(move || format!("pane-workspace-{selector}"))
        .min_w(m::SPACE_10)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(m::font_size_sm())
        .font_weight(m::font_weight_regular())
        .text_color(cx.theme().colors().text_muted)
        .map(|mut d| {
            d.style().flex_shrink = Some(GIVES_WAY);
            d
        })
        .child(workspace)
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
