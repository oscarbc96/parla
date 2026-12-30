//! Copy buttons confirm: the copy icon turns into a check in the success
//! colour, the label (or the tooltip and accessible name of an icon-only
//! button) says "Copied", and after [`metrics::duration_feedback`] it goes back. A
//! polite live region announces "Copied" once; focus stays on the button.
//!
//! One [`CopyFeedback`] global holds what shows "Copied" (a key and a
//! generation) and ONE one-shot revert timer, which exists only while
//! something shows "Copied": no idle timer, no polling. Pressing again, on
//! the same or another button, replaces the timer (dropping a task cancels
//! it) and restarts the delay. The check pops in ([`crate::motion::pop`]);
//! reduced motion ([`crate::motion::still`]) shows it without the pop.
//!
//! The same mark confirms actions that copy nothing ([`succeed`]): save,
//! remind and schedule.
//!
//! A mark belongs to what it confirms: the key names the subject (the
//! message, the conversation, the copied link), and [`clear`] takes the mark
//! away when the action is undone or fails.
//!
//! Every copy BUTTON goes through [`copy`], [`copy_icon_button`] or
//! [`label`] with [`live_region`]. The deliberate exceptions, which keep
//! writing to the clipboard themselves (the source guard test lists them):
//!
//! - menu items that copy and close the menu keep `Toasts::copy_link`'s
//!   "Link copied" toast (`toast_stack.rs`, called from the menus), and Copy
//!   text its "Text copied" one;
//! - the copy of selected message text (`text_selection.rs`): a key, not a
//!   button;
//! - the text input's cut and copy (`text_input`): editing, not a button;
//! - `plugin_runtime/src/ui.rs` `UiRequest::Copy`: the plugin API, no button;
//! - `apps/web/src/session/calls.rs` guest link: its own toast.

use domain::{ConversationId, MessageId};
use gpui::{
    AnimationExt as _, AnyElement, App, ClipboardItem, Div, ElementId, Global, IntoElement as _,
    SharedString, Stateful, Task, div, point, prelude::*,
};
use themes::{Theme, ThemeColors, metrics};

use crate::controls::{IconButtonSize, icon_button_with_glyph};
use crate::icon::{Icon, IconName};

/// What shows "Copied" right now.
#[derive(Default)]
pub struct CopyFeedback {
    shown: Option<(SharedString, u64)>,
    next: u64,
    revert: Option<Task<()>>,
}

impl Global for CopyFeedback {}

/// Writes `item` to the clipboard and shows "Copied" on the control with
/// `key` for [`metrics::duration_feedback`]. Replaces any earlier confirmation.
pub fn copy(key: impl Into<SharedString>, item: ClipboardItem, cx: &mut App) {
    cx.write_to_clipboard(item);
    succeed(key, cx);
}

/// The success mark of an action that copies nothing (save, remind, schedule):
/// the check shows on the control with `key` for [`metrics::duration_feedback`], on the
/// same one timer as the copy confirmation.
pub fn succeed(key: impl Into<SharedString>, cx: &mut App) {
    let key = key.into();
    let generation = {
        let g = cx.default_global::<CopyFeedback>();
        g.next += 1;
        g.shown = Some((key, g.next));
        g.next
    };
    let task = cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(metrics::duration_feedback())
            .await;
        cx.update(|cx| expire(generation, cx));
    });
    // Dropping the earlier task cancels its timer.
    cx.global_mut::<CopyFeedback>().revert = Some(task);
    cx.refresh_windows();
}

/// Takes the mark of `key` away at once and drops its timer; another key's
/// mark stays.
pub fn clear(key: &str, cx: &mut App) {
    if !is_copied(key, cx) {
        return;
    }
    let g = cx.global_mut::<CopyFeedback>();
    g.shown = None;
    g.revert = None;
    cx.refresh_windows();
}

/// Where the success mark of saving message `id` shows.
pub fn save_key(id: &MessageId) -> SharedString {
    format!("save-{}-{}", id.conversation.0, id.ts.0).into()
}

/// Where the success mark of a reminder about message `id` shows.
pub fn remind_key(id: &MessageId) -> SharedString {
    format!("remind-{}-{}", id.conversation.0, id.ts.0).into()
}

/// Where the success mark of scheduling a message in `c` shows.
pub fn schedule_key(c: &ConversationId) -> SharedString {
    format!("schedule-{}", c.0).into()
}

fn expire(generation: u64, cx: &mut App) {
    let g = cx.global_mut::<CopyFeedback>();
    if g.shown.as_ref().is_some_and(|(_, n)| *n == generation) {
        g.shown = None;
        if let Some(task) = g.revert.take() {
            // This is the finishing task itself: let it end, do not cancel.
            task.detach();
        }
        cx.refresh_windows();
    }
}

/// Shows "Copied" on `key` without a revert timer: for fixtures and visual
/// scenarios, which freeze the frame (nothing is copied, nothing pends).
pub fn mark_copied(key: impl Into<SharedString>, cx: &mut App) {
    let g = cx.default_global::<CopyFeedback>();
    g.next += 1;
    g.shown = Some((key.into(), g.next));
    g.revert = None;
}

/// The generation of the confirmation showing on `key`, if any.
fn generation(key: &str, cx: &App) -> Option<u64> {
    let g = cx.try_global::<CopyFeedback>()?;
    g.shown
        .as_ref()
        .and_then(|(k, n)| (k.as_ref() == key).then_some(*n))
}

/// Whether the control with `key` shows "Copied".
pub fn is_copied(key: &str, cx: &App) -> bool {
    generation(key, cx).is_some()
}

/// Whether a revert timer exists (a test hook).
pub fn pending(cx: &App) -> bool {
    cx.try_global::<CopyFeedback>()
        .is_some_and(|g| g.shown.is_some() || g.revert.is_some())
}

/// The confirmation text, "Copied".
pub fn copied_text(cx: &App) -> SharedString {
    t!(cx, "copy-feedback-copied").into_owned().into()
}

/// `normal` while `key` is not copied, "Copied" while it is: the label of a
/// labelled copy button.
pub fn label(key: &str, normal: impl Into<SharedString>, cx: &App) -> SharedString {
    if is_copied(key, cx) {
        copied_text(cx)
    } else {
        normal.into()
    }
}

/// A visually hidden polite live region saying "Copied", present only while
/// `key` shows it, so a screen reader announces it once. Add it as a child
/// of the button.
pub fn live_region(key: &str, cx: &App) -> Option<Stateful<Div>> {
    is_copied(key, cx).then(|| live_region_element(copied_text(cx)))
}

/// [`live_region`] for a caller that already knows it is copied and holds a
/// localizer instead of the app.
pub fn live_region_for(l: &i18n::Localizer) -> Stateful<Div> {
    live_region_element(t!(l, "copy-feedback-copied").into_owned().into())
}

fn live_region_element(text: SharedString) -> Stateful<Div> {
    div()
        .id("copy-feedback-live")
        .debug_selector(|| "copy-feedback-live".into())
        .role(gpui::Role::Status)
        .aria_label(text)
        .a11y_synthetic_children(crate::a11y::polite_live_region)
        .absolute()
        .size_0()
        .overflow_hidden()
}

/// The live region of a success mark, saying `text` while `key` shows it.
pub fn live_region_saying(key: &str, text: SharedString, cx: &App) -> Option<Stateful<Div>> {
    is_copied(key, cx).then(|| live_region_element(text))
}

/// The glyph of an icon-only copy button (or any control with a success mark):
/// `icon` while `key` shows nothing, a check in the success colour while it
/// does, popping in unless motion is [`still`](crate::motion::still). The
/// animation id carries the generation, so a repeat press plays it again.
pub fn glyph(
    key: &str,
    icon: IconName,
    size: gpui::Pixels,
    normal: gpui::Hsla,
    success: gpui::Hsla,
    cx: &App,
) -> AnyElement {
    let Some(generation) = generation(key, cx) else {
        return Icon::new(icon).size(size).color(normal).into_any_element();
    };
    let check = Icon::new(IconName::Check).size(size).color(success);
    // A box of the icon's size, so the pop never moves what is around it.
    let slot = div()
        .debug_selector(|| "copy-feedback-copied".into())
        .size(size)
        .flex()
        .flex_none()
        .items_center()
        .justify_center();
    let mark = div()
        .debug_selector(|| "copy-feedback-check".into())
        .flex_none()
        .child(check);
    if crate::motion::still(cx) {
        return slot.child(mark).into_any_element();
    }
    slot.child(mark.with_animation(
        ElementId::NamedInteger("copy-feedback".into(), generation),
        crate::motion::pop(),
        |el, t| {
            if t < 1.0 {
                el.scale(POP_FROM + (1.0 - POP_FROM) * t, point(0.5, 0.5))
            } else {
                el
            }
        },
    ))
    .into_any_element()
}

/// The scale the check pops from.
const POP_FROM: f32 = 0.6;

/// An icon-only copy button: the copy icon and `label` normally; a check and
/// "Copied" (tooltip and accessible name) while `key` is copied. `item` builds
/// what to put on the clipboard when pressed (`None` copies nothing).
#[allow(clippy::too_many_arguments)]
pub fn copy_icon_button(
    id: impl Into<ElementId>,
    key: SharedString,
    label: impl Into<SharedString>,
    size: IconButtonSize,
    theme: &Theme,
    cx: &App,
    item: impl Fn(&mut App) -> Option<ClipboardItem> + 'static,
) -> Stateful<Div> {
    let press_key = key.clone();
    copy_icon_button_with(
        id,
        key,
        label,
        size,
        theme.colors(),
        theme.status().success,
        cx,
        move |_, cx| {
            if let Some(item) = item(cx) {
                copy(press_key.clone(), item, cx);
            }
        },
    )
}

/// [`copy_icon_button`] for a press that does its own copying (an image read
/// off the main thread): `on_press` must end in [`copy`] with `key`. Takes the
/// colours explicitly for a surface with its own ground (the media viewer).
#[allow(clippy::too_many_arguments)]
pub fn copy_icon_button_with(
    id: impl Into<ElementId>,
    key: SharedString,
    label: impl Into<SharedString>,
    size: IconButtonSize,
    colors: &ThemeColors,
    success: gpui::Hsla,
    cx: &App,
    on_press: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> Stateful<Div> {
    let icon_size = match size {
        IconButtonSize::Large => metrics::ICON_SIZE_LG,
        IconButtonSize::Small => metrics::ICON_SIZE_SM,
    };
    let label = self::label(&key, label, cx);
    let glyph = glyph(
        &key,
        IconName::Copy,
        icon_size,
        colors.text_muted,
        success,
        cx,
    );
    let live = live_region(&key, cx);
    icon_button_with_glyph(
        id,
        label,
        size,
        false,
        colors.element_hover,
        colors,
        glyph,
        on_press,
    )
    .children(live)
}

/// A small labelled copy button with an icon (see
/// [`controls::small_button_with_icon`](crate::controls::small_button_with_icon)):
/// the icon becomes a check and the label "Copied" while `key` is copied. The
/// caller adds the click handler and ends it in [`copy`] with `key`.
pub fn small_button(
    id: impl Into<ElementId>,
    key: &str,
    label: impl Into<SharedString>,
    kind: crate::controls::ButtonKind,
    theme: &Theme,
    cx: &App,
) -> Stateful<Div> {
    let colors = theme.colors();
    let glyph = glyph(
        key,
        IconName::Copy,
        metrics::ICON_SIZE_SM,
        crate::controls::small_button_glyph_color(kind, colors),
        theme.status().success,
        cx,
    );
    crate::controls::small_button_with_glyph(id, glyph, self::label(key, label, cx), kind, colors)
        .children(live_region(key, cx))
}
