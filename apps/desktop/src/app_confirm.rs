//! The in-app confirmation for a step that cannot be undone (remove a
//! workspace, delete all data, sign out, clear the cache, reset settings): a
//! title, one line and Cancel / a filled danger confirm. The main window and
//! the Settings window own a slot and draw its scrim; the system prompt had no
//! way to show the danger button.

use std::rc::Rc;

use components::{ChecklistRow, ConfirmDialog, ConfirmEvent};
use gpui::{
    App, Context, Entity, Focusable as _, IntoElement, Subscription, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// A window that can show the app confirmation.
pub trait ConfirmHost: Sized + 'static {
    fn confirm_slot(&mut self) -> &mut Option<ConfirmPane<Self>>;

    /// Where the focus goes after the dialog closes without confirming.
    fn focus_after_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

/// What a confirm runs on the host window, given whether each checklist row
/// was ticked.
type ConfirmThen<V> = Box<dyn FnOnce(&mut V, &[bool], &mut Window, &mut Context<V>)>;

/// What the extra button runs; the dialog stays open.
pub type ExtraAction = Rc<dyn Fn(Entity<ConfirmDialog>, &mut Window, &mut App)>;

/// An open confirmation: the dialog and what a confirm runs.
pub struct ConfirmPane<V: ConfirmHost> {
    dialog: Entity<ConfirmDialog>,
    then: ConfirmThen<V>,
    extra: Option<ExtraAction>,
    _sub: Subscription,
}

impl<V: ConfirmHost> ConfirmPane<V> {
    /// The dialog, for a test that reads its title or danger flag.
    pub fn dialog(&self) -> &Entity<ConfirmDialog> {
        &self.dialog
    }
}

/// What a confirm shows beyond its title and body.
#[derive(Default)]
pub struct Extras {
    /// What the step removes; optional rows toggle.
    pub checklist: Vec<ChecklistRow>,
    /// A name to type before the confirm button wakes.
    pub typed: Option<String>,
    /// A muted line under the title.
    pub subtitle: Option<String>,
    /// A secondary button left of Cancel and what it runs.
    pub extra: Option<(String, ExtraAction)>,
}

/// Asks `title` with `detail`, Cancel (the default) and `ok`; runs `then` only
/// on `ok`, with whether each checklist row was ticked. `danger` fills the
/// confirm button in the danger colour; `icon` leads the title in a tile. One
/// at a time.
#[allow(clippy::too_many_arguments)]
pub fn open<V: ConfirmHost>(
    host: &mut V,
    title: String,
    detail: String,
    ok: String,
    danger: bool,
    icon: Option<components::icon::IconName>,
    extras: Extras,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, &[bool], &mut Window, &mut Context<V>) + 'static,
) {
    if host.confirm_slot().is_some() {
        return;
    }
    let (extra_label, extra) = match extras.extra {
        Some((label, f)) => (Some(label), Some(f)),
        None => (None, None),
    };
    let dialog = cx.new(|cx| {
        let mut d = ConfirmDialog::new(title, detail, ok, cx)
            .danger(danger)
            .icon(icon)
            .checklist_rows(extras.checklist)
            .subtitle(extras.subtitle.unwrap_or_default());
        if let Some(label) = extra_label {
            d = d.extra(label);
        }
        match extras.typed {
            Some(name) => d.require_typed(name, cx),
            None => d,
        }
    });
    let focus = dialog.read(cx).focus_handle(cx);
    let sub = cx.subscribe_in(
        &dialog,
        window,
        |this: &mut V,
         _: &Entity<ConfirmDialog>,
         ev: &ConfirmEvent,
         window: &mut Window,
         cx: &mut Context<V>| {
            if *ev == ConfirmEvent::Extra {
                let pane = this.confirm_slot().as_ref();
                if let Some((f, d)) = pane.and_then(|p| Some((p.extra.clone()?, p.dialog.clone())))
                {
                    f(d, window, cx);
                }
                return;
            }
            close(this, *ev == ConfirmEvent::Confirm, window, cx);
        },
    );
    window.focus(&focus, cx);
    *host.confirm_slot() = Some(ConfirmPane {
        dialog,
        then: Box::new(then),
        extra,
        _sub: sub,
    });
    cx.notify();
}

/// Answers and closes the dialog, if open. The confirm action runs first; a
/// cancel gives the focus back to the window.
pub fn close<V: ConfirmHost>(
    host: &mut V,
    confirmed: bool,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let Some(pane) = host.confirm_slot().take() else {
        return;
    };
    let ConfirmPane {
        then, dialog, _sub, ..
    } = pane;
    if confirmed {
        let ticked = dialog.read(cx).ticked();
        then(host, &ticked, window, cx);
    } else {
        host.focus_after_confirm(window, cx);
    }
    cx.notify();
}

/// The dimmed overlay with the dialog on top; a click outside cancels.
pub fn render<V: ConfirmHost>(pane: &ConfirmPane<V>, cx: &mut Context<V>) -> impl IntoElement {
    let overlay = parla_tokens(cx.theme()).bg_overlay;
    div()
        .id("app-confirm-scrim")
        .debug_selector(|| "app-confirm-dialog".into())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .px(metrics::SPACE_6)
        .pt(metrics::LAYOUT_DIALOG_TOP)
        .bg(overlay)
        .occlude()
        .child(
            div()
                .w_full()
                .max_w(metrics::LAYOUT_DIALOG_SM)
                .on_mouse_down_out(cx.listener(
                    |this: &mut V,
                     _: &gpui::MouseDownEvent,
                     window: &mut Window,
                     cx: &mut Context<V>| { close(this, false, window, cx) },
                ))
                .child(pane.dialog.clone()),
        )
}
