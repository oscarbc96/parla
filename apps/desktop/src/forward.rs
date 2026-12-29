//! The Forward dialog's host, shared by the main window and pop-outs: the
//! host owns an `Option<ForwardPane>` and calls [`open`], [`close`] and
//! [`render_scrim`]. Confirming sends through the session.

use components::{ForwardDialog, ForwardEvent, SwitchItem, SwitchKind, SwitchTarget};
use domain::MessageId;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable as _, IntoElement, Subscription, Window, div,
    prelude::*,
};
use settings::SettingsStore;
use themes::ActiveTheme as _;

use crate::session::WorkspaceSession;

/// An open forward dialog.
pub struct ForwardPane {
    dialog: Entity<ForwardDialog>,
    _sub: Subscription,
}

impl ForwardPane {
    pub fn dialog(&self) -> &Entity<ForwardDialog> {
        &self.dialog
    }
}

/// A window that can show the forward dialog.
pub trait ForwardHost: Sized + 'static {
    fn forward_slot(&mut self) -> &mut Option<ForwardPane>;
    /// Where focus goes when the dialog closes (the composer).
    fn forward_return_focus(&self, cx: &App) -> Option<FocusHandle>;
}

/// The conversations the dialog offers: the session's channels, groups and
/// direct messages the user is in.
pub fn forward_items(session: &WorkspaceSession, cx: &App) -> Vec<SwitchItem> {
    let l = i18n::gpui::localizer(cx);
    let state = session.state();
    let index = session.member_index();
    let now = components::now(cx);
    let mut items = Vec::new();
    for c in state.conversations.values().filter(|c| {
        !c.is_archived
            && (c.is_member
                || matches!(
                    c.kind,
                    domain::ConversationKind::Direct | domain::ConversationKind::Group
                ))
    }) {
        let member = match c.kind {
            domain::ConversationKind::Direct => c.peer.as_ref().and_then(|p| state.members.get(p)),
            _ => None,
        };
        let kind = match c.kind {
            domain::ConversationKind::Channel => SwitchKind::Channel,
            domain::ConversationKind::PrivateChannel => SwitchKind::PrivateChannel,
            domain::ConversationKind::Direct => SwitchKind::Direct,
            domain::ConversationKind::Group => SwitchKind::Group,
        };
        items.push(SwitchItem {
            workspace: state.workspace.clone(),
            target: SwitchTarget::Conversation(c.id.clone()),
            label: components::sidebar::conversation_label(state, &index, c, &l)
                .to_string()
                .into(),
            workspace_name: gpui::SharedString::default(),
            unread: c.unread && !state.is_muted(c),
            mentions: c.mentions,
            joined: true,
            kind,
            initials: gpui::SharedString::default(),
            avatar: member
                .and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_XS.as_f32()))
                .cloned(),
            presence: c.peer.as_ref().and_then(|p| state.presence.get(p).copied()),
            context: None,
            group: components::SwitchGroup::default(),
            meta: gpui::SharedString::default(),
            highlights: Vec::new(),
            keywords: member
                .map(|m| components::person_keywords(m, state, now))
                .unwrap_or_default(),
        });
    }
    items
}

/// Opens the dialog for message `id` (`file_name` names its file when the
/// message is not loaded), unless the service cannot forward or one is open.
pub fn open<V: ForwardHost>(
    host: &mut V,
    session: Entity<WorkspaceSession>,
    id: MessageId,
    file_name: Option<String>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    if host.forward_slot().is_some() || !session.read(cx).can_forward() {
        return;
    }
    let l = i18n::gpui::localizer(cx);
    let clock = cx.global::<SettingsStore>().current().messages.clock;
    let quote =
        components::forward_quote(session.read(cx), &id, file_name.as_deref(), clock, &l, cx);
    let items = forward_items(session.read(cx), cx);
    let dialog = cx.new(|cx| ForwardDialog::new(items, Some(quote), cx));
    let sub = cx.subscribe_in(
        &dialog,
        window,
        move |this, _, ev: &ForwardEvent, window, cx| {
            if let ForwardEvent::Confirm { to, note } = ev {
                let (to, note) = (to.clone(), note.clone());
                session.update(cx, |s, cx| s.forward(id.clone(), to, note, cx));
            }
            close(this, window, cx);
        },
    );
    let focus = dialog.read(cx).focus_handle(cx);
    window.focus(&focus, cx);
    *host.forward_slot() = Some(ForwardPane { dialog, _sub: sub });
    cx.notify();
}

/// Closes the dialog, if open, and returns focus to the composer.
pub fn close<V: ForwardHost>(host: &mut V, window: &mut Window, cx: &mut Context<V>) {
    if host.forward_slot().take().is_none() {
        return;
    }
    if let Some(focus) = host.forward_return_focus(cx) {
        window.focus(&focus, cx);
    }
    cx.notify();
}

/// The dimmed overlay with the dialog on top; a click outside cancels.
pub fn render_scrim<V: ForwardHost>(pane: &ForwardPane, cx: &mut Context<V>) -> impl IntoElement {
    let overlay = themes::parla_tokens(cx.theme()).bg_overlay;
    div()
        .id("forward-scrim")
        .debug_selector(|| "forward-scrim".into())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .px(themes::metrics::SPACE_6)
        .pt(themes::metrics::LAYOUT_DIALOG_TOP)
        .bg(overlay)
        .occlude()
        .child(
            div()
                .w_full()
                .max_w(themes::metrics::LAYOUT_DIALOG_MD)
                .on_mouse_down_out(cx.listener(|this, _, window, cx| close(this, window, cx)))
                .child(pane.dialog.clone()),
        )
}
