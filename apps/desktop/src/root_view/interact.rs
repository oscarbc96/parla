//! App interactions in the window: the dialog an app opens, the toast for a
//! failed press, submit or shortcut, and the global app shortcuts in the
//! command palette.

use components::{AppFormChoices, AppFormDialog, AppFormEvent, CommandItem, TimelineSource as _};
use domain::{
    ControlOption, ConversationId, ConversationKind, FormFieldKind, Input, InteractFailure,
    ShortcutScope, WorkspaceState,
};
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

/// The people and conversations already loaded, by name, for a dialog's
/// pickers.
fn form_choices(
    state: &WorkspaceState,
    current: Option<ConversationId>,
    l: &i18n::Localizer,
) -> AppFormChoices {
    let option = |label: std::sync::Arc<str>, value: &str| ControlOption {
        label,
        value: value.into(),
    };
    let mut choices = AppFormChoices {
        current: current.map(|c| c.0.to_string().into()),
        ..AppFormChoices::default()
    };
    choices.people = state
        .members
        .values()
        .filter(|m| !m.deleted)
        .map(|m| option(domain::timeline::user_name(Some(m), l).into(), &m.id.0))
        .collect();
    for c in state.conversations.values().filter(|c| !c.is_archived) {
        let channel = matches!(
            c.kind,
            ConversationKind::Channel | ConversationKind::PrivateChannel
        );
        let name = match &c.peer {
            Some(peer) => domain::timeline::user_name(state.members.get(peer), l).into(),
            None if channel => c.name.clone(),
            None => domain::sidebar::group_member_names(state, c).unwrap_or_else(|| c.name.clone()),
        };
        let o = option(name, &c.id.0);
        if c.kind == ConversationKind::Channel {
            choices.channels.push(o.clone());
        }
        choices.conversations.push(o);
    }
    for list in [
        &mut choices.people,
        &mut choices.conversations,
        &mut choices.channels,
    ] {
        list.sort_by_cached_key(|o| (o.label.to_lowercase(), o.value.clone()));
    }
    choices
}

impl RootView {
    /// Follows the session's interactions: opens, updates or closes the form
    /// and toasts a failure once.
    pub(super) fn sync_interact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let (form, errors, submitting, failure, failure_message, failed_press) = {
            let b = &session.read(cx).state().interact;
            (
                b.form.clone(),
                b.form_errors.clone(),
                b.submitting,
                b.failure,
                b.failure_message.clone(),
                b.failed_press.clone(),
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
            let mut toast = components::Toast::new(components::ToastKind::Error, text);
            // A press the provider refused can still be made in its own client.
            let elsewhere = failed_press.filter(|_| f == InteractFailure::Press);
            if let Some(url) = elsewhere.and_then(|id| session.read(cx).web_url(&id)) {
                let label = t!(
                    l,
                    "interact-open-in",
                    provider = session.read(cx).provider_name()
                );
                toast = toast.action(label.into_owned(), move |cx| cx.open_url(&url));
            }
            components::Toasts::push(cx, toast);
            session.update(cx, |s, cx| s.apply(Input::DismissInteractFailure, cx));
        }
        match form {
            None => self.close_app_form(window, cx),
            Some(form) => {
                let open = self
                    .app_form
                    .as_ref()
                    .filter(|p| p.form_id == form.id)
                    .map(|p| p.dialog.clone());
                // The pickers get their choices once, when the first one shows,
                // which may be in a later step.
                let choices = (form
                    .fields
                    .iter()
                    .any(|f| matches!(f.kind, FormFieldKind::Pick { .. }))
                    && !open.as_ref().is_some_and(|d| d.read(cx).has_choices()))
                .then(|| {
                    let l = i18n::gpui::localizer(cx);
                    let current = self.shown_conversation(cx).cloned();
                    form_choices(session.read(cx).state(), current, &l)
                });
                if let Some(dialog) = open {
                    dialog.update(cx, |d, cx| {
                        d.sync(&form, &errors, submitting, cx);
                        if let Some(choices) = choices {
                            d.set_choices(choices, cx);
                        }
                    });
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
                if let Some(choices) = choices {
                    dialog.update(cx, |d, cx| d.set_choices(choices, cx));
                }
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
