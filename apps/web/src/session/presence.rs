//! Presence: the provider is told who is on screen, and only when that set
//! changes.

use super::*;

impl WebSession {
    /// The people on screen: the peers of the direct messages the sidebar
    /// lists (open and not archived, as `build_rows_sections` shows them),
    /// the open conversation's peer and the open profile (never ourselves).
    /// Reads the conversations directly: no sidebar rows are built.
    fn visible_people(&self) -> Vec<UserId> {
        let selected = self.selected.as_ref();
        let direct = |c: &domain::Conversation| c.kind == domain::ConversationKind::Direct;
        let mut set: BTreeSet<UserId> = self
            .state
            .conversations
            .values()
            .filter(|c| direct(c) && !c.is_archived && (c.is_open || selected == Some(&c.id)))
            .filter_map(|c| c.peer.clone())
            .collect();
        set.extend(
            selected
                .and_then(|id| self.state.conversations.get(id))
                .filter(|c| direct(c))
                .and_then(|c| c.peer.clone()),
        );
        set.extend(self.state.open_profile.clone());
        set.retain(|u| self.state.self_user.as_ref() != Some(u));
        set.into_iter().collect()
    }

    /// Hands the reducer the people on screen when the conversation list
    /// moved; it tells the provider only when the set differs from the one
    /// it holds. Nothing runs between changes.
    pub(super) fn sync_presence_watch(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.people_dirty) || !self.caps.presence_watch || !self.ready {
            return;
        }
        let users = self.visible_people();
        for e in reduce(&mut self.state, Input::WatchPresence(users)) {
            self.run_effect(e, cx);
        }
    }

    /// `ProviderCall::WatchPresence`: replaces the watched set.
    pub(super) fn watch_presence(&self, users: Vec<UserId>, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        cx.spawn(async move |_, _| {
            if let Err(e) = p.watch_presence(&users).await {
                log::debug!("watch presence failed: {e}");
            }
        })
        .detach();
    }
}
