//! The quick switcher: Cmd+K (Ctrl+K elsewhere) or the sidebar's search field
//! opens a list of conversations and people over the window; a choice opens
//! the conversation (the address follows) or the person's direct message,
//! which the session asks the provider for when there is none yet.

use components::{
    PickerEvent, QuickSwitcher, RecentKey, SidebarEvent, SwitchDelegate, SwitchGroup, SwitchItem,
    SwitchKind, SwitchTarget,
};

use domain::ConversationKind;
use gpui::{App, Focusable as _};
use settings::WorkspaceKey;

use super::*;

/// Conversations remembered as recent, newest first (this session only).
const RECENT_KEPT: usize = 20;

/// What the shell keeps for the switcher.
#[derive(Default)]
pub(super) struct Switcher {
    open: Option<Open>,
    recent: Vec<RecentKey>,
    /// The choice whose composer gets the keyboard once it is on screen.
    focus_after: Option<SwitchTarget>,
}

/// The open switcher.
struct Open {
    picker: Entity<QuickSwitcher>,
    _sub: Subscription,
}

impl Shell {
    /// Opens the switcher when the sidebar's search field is pressed.
    pub(super) fn watch_sidebar(
        sidebar: &Entity<Sidebar<WebSession>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(sidebar, window, |this, _, ev: &SidebarEvent, window, cx| {
            if matches!(ev, SidebarEvent::QuickSwitch) {
                this.toggle_switcher(window, cx);
            }
        })
    }

    /// The open switcher, if any.
    pub fn switcher(&self) -> Option<&Entity<QuickSwitcher>> {
        self.switcher.open.as_ref().map(|o| &o.picker)
    }

    /// Cmd+K (Ctrl+K elsewhere): opens the switcher, or closes it.
    pub(super) fn switch_shortcut(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &ev.keystroke;
        if k.key != "k" || !k.modifiers.secondary(cx) || k.modifiers.shift || k.modifiers.alt {
            return false;
        }
        self.toggle_switcher(window, cx)
    }

    /// Opens or closes the switcher; whether it did (the browser keeps its
    /// own Ctrl+K when it did not).
    fn toggle_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.switcher.open.is_some() {
            self.close_switcher(window, cx);
            return true;
        }
        // Another dialog or panel has the window.
        if self.overlay.is_some() || self.settings.is_some() || !self.session.read(cx).ready() {
            return false;
        }
        let items = self.switch_items(cx);
        let picker = cx.new(|cx| {
            QuickSwitcher::new(SwitchDelegate::new(items, self.switcher.recent.clone()), cx)
        });
        let sub = cx.subscribe_in(
            &picker,
            window,
            |this, picker, ev: &PickerEvent, window, cx| {
                let chosen = match ev {
                    PickerEvent::Confirmed(_) => picker.read(cx).delegate().chosen().cloned(),
                    PickerEvent::Dismissed => None,
                };
                this.close_switcher(window, cx);
                if let Some(item) = chosen {
                    this.choose(item.target, cx);
                }
            },
        );
        self.switcher.focus_after = None;
        let focus = picker.read(cx).focus_handle(cx);
        self.switcher.open = Some(Open {
            picker: picker.clone(),
            _sub: sub,
        });
        self.set_overlay(Some((picker.into(), focus)), window, cx);
        true
    }

    /// Closes the switcher; the keyboard goes to the composer, as on desktop.
    pub(super) fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.open.take().is_some() {
            self.set_overlay(None, window, cx);
            self.focus_pane(window, cx);
        }
    }

    /// Opens what was chosen. The sessions's own selection moves the address.
    fn choose(&mut self, target: SwitchTarget, cx: &mut Context<Self>) {
        // Set first: the shell sees the opening through the session's notify.
        self.switcher.focus_after = Some(target.clone());
        let acted = self.session.update(cx, |s, cx| match target {
            SwitchTarget::Conversation(c) => {
                s.open(c, cx);
                true
            }
            SwitchTarget::Person(u) => s.open_direct(u, cx),
            SwitchTarget::Thread(_) | SwitchTarget::File(_) => false,
        });
        if !acted {
            self.switcher.focus_after = None;
        }
    }

    /// Remembers an opened conversation for the switcher's recents.
    pub(super) fn remember(&mut self, c: &ConversationId) {
        let key = (self.workspace_key(), SwitchTarget::Conversation(c.clone()));
        self.switcher.recent.retain(|k| *k != key);
        self.switcher.recent.insert(0, key);
        self.switcher.recent.truncate(RECENT_KEPT);
    }

    /// Once the chosen conversation is on screen its composer gets the
    /// keyboard, unless a dialog or panel has the window meanwhile. The wish
    /// ends when the choice cannot come any more (a failure, another opening).
    pub(super) fn focus_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.switcher.focus_after.clone() else {
            return;
        };
        let session = self.session.read(cx);
        let wanted = match &target {
            SwitchTarget::Conversation(c) => Some(c.clone()),
            SwitchTarget::Person(u) => session.direct_with(u),
            _ => None,
        };
        let on_screen = self
            .pane
            .as_ref()
            .is_some_and(|p| wanted.as_ref() == Some(&p.conversation));
        if !on_screen {
            // A direct message still on its way keeps the wish alive.
            let waiting =
                matches!(&target, SwitchTarget::Person(u) if session.direct_pending() == Some(u));
            if !waiting {
                self.switcher.focus_after = None;
            }
            return;
        }
        self.switcher.focus_after = None;
        if self.overlay.is_none() && self.settings.is_none() {
            self.focus_pane(window, cx);
        }
    }

    fn workspace_key(&self) -> WorkspaceKey {
        WorkspaceKey::new("native", self.ws.clone())
    }

    /// Channels, group and direct messages the user is in, then the people
    /// who have no direct message yet (only where one can be opened).
    fn switch_items(&self, cx: &App) -> Vec<SwitchItem> {
        let l = i18n::gpui::localizer(cx);
        let clock = settings::Settings::default().messages.clock;
        let now = components::now(cx);
        let ws = self.workspace_key();
        let session = self.session.read(cx);
        let state = session.state();
        let index = components::MemberIndex::build(state);
        let avatar = themes::metrics::LAYOUT_AVATAR_XS.as_f32();
        let mut items = Vec::new();
        for c in state.conversations.values().filter(|c| {
            !c.is_archived
                && (c.is_member
                    || matches!(c.kind, ConversationKind::Direct | ConversationKind::Group))
        }) {
            let member = match c.kind {
                ConversationKind::Direct => c.peer.as_ref().and_then(|p| state.members.get(p)),
                _ => None,
            };
            let kind = match c.kind {
                ConversationKind::Channel => SwitchKind::Channel,
                ConversationKind::PrivateChannel => SwitchKind::PrivateChannel,
                ConversationKind::Direct => SwitchKind::Direct,
                ConversationKind::Group => SwitchKind::Group,
            };
            items.push(SwitchItem {
                workspace: ws.clone(),
                target: SwitchTarget::Conversation(c.id.clone()),
                label: components::sidebar::conversation_label(state, &index, c, &l)
                    .to_string()
                    .into(),
                workspace_name: Default::default(),
                unread: c.unread && !c.is_muted,
                mentions: c.mentions,
                joined: true,
                kind,
                initials: member
                    .and_then(components::sidebar::best_name)
                    .map(|n| components::badge::initials(n.as_ref()).into())
                    .unwrap_or_default(),
                avatar: member.and_then(|m| m.avatar_for(avatar)).cloned(),
                presence: c.peer.as_ref().and_then(|p| state.presence.get(p).copied()),
                context: member
                    .and_then(|m| components::quick_switcher::person_context(m, now, clock, &l)),
                group: SwitchGroup::default(),
                meta: Default::default(),
                highlights: Vec::new(),
            });
        }
        if !state.caps.open_direct {
            return items;
        }
        let with_dm: std::collections::HashSet<_> = state
            .conversations
            .values()
            .filter(|c| c.kind == ConversationKind::Direct && !c.is_archived)
            .filter_map(|c| c.peer.as_ref())
            .collect();
        for m in state.members.values().filter(|m| {
            !m.deleted && Some(&m.id) != state.self_user.as_ref() && !with_dm.contains(&m.id)
        }) {
            let Some(label) = components::sidebar::best_name(m) else {
                continue;
            };
            items.push(SwitchItem {
                workspace: ws.clone(),
                target: SwitchTarget::Person(m.id.clone()),
                label: label.to_string().into(),
                workspace_name: Default::default(),
                unread: false,
                mentions: 0,
                joined: true,
                kind: SwitchKind::Person,
                initials: components::badge::initials(label.as_ref()).into(),
                avatar: m.avatar_for(avatar).cloned(),
                presence: state.presence.get(&m.id).copied(),
                context: components::quick_switcher::person_context(m, now, clock, &l),
                group: SwitchGroup::default(),
                meta: Default::default(),
                highlights: Vec::new(),
            });
        }
        items
    }
}
