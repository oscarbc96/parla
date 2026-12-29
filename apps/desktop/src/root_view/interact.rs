//! App interactions in the window: the dialog an app opens, the toast for a
//! failed press, submit or shortcut, and the global app shortcuts in the
//! command palette.

use components::{AppFormDialog, AppFormEvent, CommandItem};
use domain::{Input, InteractFailure, ShortcutScope};
use gpui::{Context, Entity, Focusable as _, Subscription, Window, prelude::*};

use super::RootView;

/// Palette item names of an app shortcut start with this, then its id.
pub(super) const SHORTCUT_PREFIX: &str = "app-shortcut:";

/// The app's form dialog, over the window.
pub(super) struct AppFormPane {
    pub(super) dialog: Entity<AppFormDialog>,
    form_id: domain::FormId,
    _sub: Subscription,
}

impl RootView {
    /// Follows the session's interactions: opens, updates or closes the form
    /// and toasts a failure once.
    pub(super) fn sync_interact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let (form, errors, submitting, failure, failure_message) = {
            let b = &session.read(cx).state().interact;
            (
                b.form.clone(),
                b.form_errors.clone(),
                b.submitting,
                b.failure,
                b.failure_message.clone(),
            )
        };
        if let Some(f) = failure {
            let l = i18n::gpui::localizer(cx);
            // The provider's own wording when the failure carries it.
            let text = match failure_message {
                Some(m) => l.text(&m).into_owned(),
                None => match f {
                    InteractFailure::Press => t!(l, "interact-failed-press"),
                    InteractFailure::Submit => t!(l, "interact-failed-submit"),
                    InteractFailure::Run => t!(l, "interact-failed-run"),
                }
                .into_owned(),
            };
            components::Toasts::push(
                cx,
                components::Toast::new(components::ToastKind::Error, text),
            );
            session.update(cx, |s, cx| s.apply(Input::DismissInteractFailure, cx));
        }
        match form {
            None => self.close_app_form(window, cx),
            Some(form) => {
                if let Some(pane) = &self.app_form
                    && pane.form_id == form.id
                {
                    pane.dialog
                        .update(cx, |d, cx| d.sync(&form, &errors, submitting, cx));
                    return;
                }
                let id = form.id.clone();
                let root = cx.entity().downgrade();
                let open_url: components::OpenUrl = std::rc::Rc::new(move |url, window, cx| {
                    let _ = root.update(cx, |root, cx| root.open_link_url(url, window, cx));
                });
                let dialog = cx.new(|cx| {
                    AppFormDialog::new(form, errors, submitting, cx)
                        .with_content(session.clone(), Some(open_url))
                });
                let target = session.clone();
                let sub = cx.subscribe_in(
                    &dialog,
                    window,
                    move |this, _, ev: &AppFormEvent, window, cx| match ev {
                        AppFormEvent::Submit(values) => {
                            let values = values.clone();
                            target.update(cx, |s, cx| s.apply(Input::SubmitForm(values), cx));
                        }
                        AppFormEvent::Close => {
                            target.update(cx, |s, cx| s.apply(Input::CloseForm, cx));
                            this.close_app_form(window, cx);
                        }
                    },
                );
                let focus = dialog.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                self.app_form = Some(AppFormPane {
                    dialog,
                    form_id: id,
                    _sub: sub,
                });
                cx.notify();
            }
        }
    }

    pub(super) fn close_app_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_form.take().is_none() {
            return;
        }
        match self.shown(cx).chat.as_ref() {
            Some(chat) => {
                let focus = chat.composer.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// The global app shortcuts of the shown workspace as palette items.
    pub(super) fn app_shortcut_items(&self, cx: &gpui::App) -> Vec<CommandItem> {
        let Some(session) = self.session() else {
            return Vec::new();
        };
        let s = session.read(cx);
        let st = s.state();
        if !st.caps.app_shortcuts || self.shown_conversation(cx).is_none() {
            return Vec::new();
        }
        let l = i18n::gpui::localizer(cx);
        st.interact
            .shortcuts
            .iter()
            .filter(|a| a.scope == ShortcutScope::Global)
            .map(|a| CommandItem {
                name: format!("{SHORTCUT_PREFIX}{}", a.id).into(),
                title: t!(
                    l,
                    "app-shortcut-title",
                    name = a.name.to_string(),
                    app = a.app_name.to_string()
                )
                .into_owned()
                .into(),
                binding: None,
            })
            .collect()
    }

    /// Runs the app shortcut a palette item names, in the shown conversation.
    pub(super) fn run_app_shortcut(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(id) = name.strip_prefix(SHORTCUT_PREFIX) else {
            return false;
        };
        let (Some(session), Some(conversation)) = (
            self.session().cloned(),
            self.shown_conversation(cx).cloned(),
        ) else {
            return true;
        };
        let shortcut = session
            .read(cx)
            .state()
            .interact
            .shortcuts
            .iter()
            .find(|a| a.scope == ShortcutScope::Global && &*a.id == id)
            .cloned();
        if let Some(shortcut) = shortcut {
            session.update(cx, |s, cx| {
                s.apply(
                    Input::RunShortcut {
                        shortcut: shortcut.into(),
                        conversation,
                        message: None,
                    },
                    cx,
                )
            });
        }
        true
    }
}
