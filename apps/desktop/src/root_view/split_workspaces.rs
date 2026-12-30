//! Panes of several workspaces in one window (`docs/design/split-panes.md`).
//! The window's workspace is its focused pane's: the sidebar, the rail and
//! the menus follow the focus. Every other pane reads and writes with its
//! own session.

use gpui::{App, Context, Entity, SharedString, Subscription, Window, WindowHandle};
use settings::WorkspaceKey;

use super::{Phase, RightPanel, RootView, start_error_phase};
use crate::session::{SessionEvent, WorkspaceSession};
use crate::split::PaneId;
use crate::split::pane::{PaneContent, PaneView};
use crate::workspaces::WorkspacesHandle;

/// What is heard from a session that only unfocused panes show.
pub(super) struct Beside {
    session: Entity<WorkspaceSession>,
    _subs: [Subscription; 2],
}

/// What a pane goes on showing when its workspace is signed in to again.
pub(super) enum Kept {
    Conversation(domain::ConversationId),
    /// A thread alone.
    Thread(domain::MessageId),
    /// A screen, which closes, or nothing yet: the selected conversation if
    /// no other pane shows it.
    Selected,
    Nothing,
}

fn workspace_of(session: &Entity<WorkspaceSession>, cx: &App) -> WorkspaceKey {
    session.read(cx).state().workspace.clone()
}

impl RootView {
    /// The session of pane `id`: its own; none while its workspace has none;
    /// else (a pane nothing was shown in yet) the window's.
    pub(super) fn pane_session(&self, id: PaneId, cx: &App) -> Option<Entity<WorkspaceSession>> {
        let pane = self.panes.get(&id).map(|p| p.read(cx));
        if pane.is_some_and(|p| p.waiting.is_some()) {
            return None;
        }
        pane.and_then(|p| p.session.clone())
            .or_else(|| self.ready.as_ref().map(|r| r.session.clone()))
    }

    /// The workspace of pane `id`, with or without a session.
    pub(super) fn pane_workspace(&self, id: PaneId, cx: &App) -> Option<WorkspaceKey> {
        let waiting = self.panes.get(&id).and_then(|p| p.read(cx).waiting.clone());
        waiting.or_else(|| Some(workspace_of(&self.pane_session(id, cx)?, cx)))
    }

    /// The workspace the header of pane `id` names: only while the panes are
    /// of two or more.
    pub(super) fn pane_workspace_name(&self, id: PaneId, cx: &App) -> Option<SharedString> {
        if !self.is_split() {
            return None;
        }
        let own = self.pane_workspace(id, cx)?;
        let mixed = self
            .tree
            .leaves()
            .any(|other| self.pane_workspace(other, cx).is_some_and(|ws| ws != own));
        if !mixed {
            return None;
        }
        self.workspaces.read(cx).display_name(&own, cx)
    }

    /// Screens and threads draw their own header: tells each the workspace its
    /// pane names, and forgets the ones no pane shows any more.
    pub(super) fn name_pane_views(&mut self, cx: &mut Context<Self>) {
        let mut named = Vec::new();
        if self.is_split() {
            for id in self.tree.leaves() {
                let Some(name) = self.pane_workspace_name(id, cx) else {
                    continue;
                };
                let pane = self.panes[&id].read(cx);
                if let Some(screen) = &pane.collection {
                    named.push((screen.kind.entity_id(), name));
                } else if let Some(RightPanel::Thread(thread)) = &pane.right {
                    named.push((thread.panel.entity_id(), name));
                }
            }
        }
        for view in std::mem::take(&mut self.named_views) {
            if !named.iter().any(|(v, _)| *v == view) {
                components::pane_workspace::set(view, None, cx);
            }
        }
        for (view, name) in named {
            components::pane_workspace::set(view, Some(name), cx);
            self.named_views.push(view);
        }
    }

    /// The pane that shows `ws`, which has no session.
    pub(super) fn pane_waiting(&self, ws: &WorkspaceKey, cx: &App) -> Option<PaneId> {
        self.tree
            .leaves()
            .find(|id| self.panes[id].read(cx).waiting.as_ref() == Some(ws))
    }

    /// What a pane says about `ws` while it has no session.
    pub(super) fn start_phase(&self, ws: &WorkspaceKey, cx: &App) -> Phase {
        let error = self.workspaces.read(cx).start_error(ws);
        error.map_or(Phase::Starting, start_error_phase)
    }

    /// The sessions the panes show, each once.
    pub(super) fn pane_sessions(&self, cx: &App) -> Vec<Entity<WorkspaceSession>> {
        let mut sessions = Vec::new();
        for id in self.tree.leaves() {
            if let Some(session) = self.pane_session(id, cx)
                && !sessions.contains(&session)
            {
                sessions.push(session);
            }
        }
        sessions
    }

    /// Another pane than the focused one that shows something of `session`.
    pub(super) fn pane_showing_workspace(
        &self,
        session: &Entity<WorkspaceSession>,
        cx: &App,
    ) -> Option<PaneId> {
        self.tree.leaves().find(|id| {
            let pane = self.panes[id].read(cx);
            *id != self.tree.focused()
                && pane.session.as_ref() == Some(session)
                && (pane.is_unfilled() || !pane.is_empty())
        })
    }

    /// The focus came to a pane of another workspace: the window's sidebar and
    /// workspace follow it. The panes stay as they are.
    pub(super) fn follow_pane_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.pane_session(self.tree.focused(), cx);
        let Some(ws) = self.pane_workspace(self.tree.focused(), cx) else {
            return;
        };
        let shown = self.ready.as_ref().map(|r| &r.session);
        if shown == session.as_ref() && self.account.as_ref() == Some(&ws) {
            return;
        }
        // An admin dialog acts on the workspace it opened in.
        self.admin = None;
        self.app_form = None;
        self.phase = match &session {
            Some(_) => Phase::Ready,
            None => self.start_phase(&ws, cx),
        };
        self.ready = session.map(|s| self.make_ready(s, window, cx));
        self.account = Some(ws.clone());
        self.rail_probe = None;
        let id = self.window_id;
        self.workspaces
            .update(cx, |w, cx| w.show_in_window(id, &ws, cx));
        self.refresh_rail_icon(cx);
        self.observe_background(cx);
        self.sync_title(window, cx);
        self.sync_interact(window, cx);
    }

    /// Tells the manager what the panes show (lean mode, images, clicks from
    /// outside) and listens to the sessions only unfocused panes show.
    pub(super) fn publish_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = if self.is_split() {
            self.tree
                .leaves()
                .filter_map(|id| {
                    let chat = self.panes.get(&id)?.read(cx).chat.as_ref();
                    Some((
                        self.pane_workspace(id, cx)?,
                        chat.map(|c| c.conversation.clone()),
                    ))
                })
                .collect()
        } else {
            Vec::new()
        };
        let now = if self.is_split() {
            self.pane_sessions(cx)
        } else {
            Vec::new()
        };
        // A session no pane shows any more lets its conversations go.
        for session in std::mem::replace(&mut self.held, now.clone()) {
            if !now.contains(&session) {
                session.update(cx, |s, cx| s.show_in_panes(None, Vec::new(), cx));
            }
        }
        let mut wanted = now;
        let focused = self.ready.as_ref().map(|r| r.session.clone());
        wanted.retain(|s| Some(s) != focused.as_ref());
        self.beside.retain(|b| wanted.contains(&b.session));
        for session in wanted {
            if self.beside.iter().any(|b| b.session == session) {
                continue;
            }
            let subs = self.watch_beside(&session, window, cx);
            self.beside.push(Beside {
                session,
                _subs: subs,
            });
        }
        let id = self.window_id;
        self.workspaces
            .update(cx, |w, cx| w.set_panes(id, shown, cx));
    }

    /// What concerns a pane, whichever pane has the focus. The rest waits
    /// until the focus brings the session's chrome back.
    fn watch_beside(
        &self,
        session: &Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        let repaint = cx.observe_in(session, window, |this, session, window, cx| {
            this.apply_restores(window, cx);
            this.fill_beside(&session, window, cx);
            cx.notify();
        });
        let events = cx.subscribe_in(
            session,
            window,
            |this, session, ev: &SessionEvent, window, cx| match ev {
                SessionEvent::DraftDeleted(key) => this.clear_deleted_draft(session, key, cx),
                SessionEvent::LateEditorDraft(late) => {
                    this.apply_late_editor_draft(session, late, cx)
                }
                SessionEvent::DraftChanged(late) => {
                    this.apply_remote_draft_change(session, late, cx)
                }
                SessionEvent::DraftDropped(d) => {
                    for c in this.composers_of(session, &d.key, cx) {
                        c.update(cx, |c, cx| c.draft_dropped(d.sent.as_ref(), cx));
                    }
                }
                SessionEvent::ConversationsClosed(gone) => {
                    this.conversations_closed(session, gone, window, cx)
                }
                SessionEvent::DirectOpened(u) => this.direct_opened(session, u, window, cx),
                SessionEvent::DirectFailed(u, why) => {
                    this.direct_failed(session, u, why, window, cx)
                }
                _ => {}
            },
        );
        [repaint, events]
    }

    /// The unfocused panes whose workspace has its session now take it.
    pub(super) fn fill_waiting_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arrived: Vec<_> = self
            .tree
            .leaves()
            .filter(|id| *id != self.tree.focused())
            .filter_map(|id| {
                let ws = self.panes[&id].read(cx).waiting.as_ref()?;
                Some((id, self.workspaces.read(cx).session(ws)?))
            })
            .collect();
        if arrived.is_empty() {
            return;
        }
        for (id, session) in &arrived {
            self.note_selection(session.clone(), true, cx);
            self.panes[id].update(cx, |p, _| p.show_session(session.clone()));
        }
        self.hold_panes(None, window, cx);
        for (_, session) in &arrived {
            self.fill_beside(session, window, cx);
        }
    }

    /// An unfocused pane that took `session` before it had a conversation
    /// open shows the one it opened, without the focus.
    fn fill_beside(
        &mut self,
        session: &Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.tree.focused();
        let unfilled = self.tree.leaves().find(|id| {
            let pane = self.panes[id].read(cx);
            *id != focused
                && pane.restore.is_none()
                && pane.is_unfilled()
                && pane.session.as_ref() == Some(session)
        });
        let Some(id) = unfilled else {
            return;
        };
        let Some(selected) = session.read(cx).selected().cloned() else {
            return;
        };
        // The focused pane is about to show it, or another one does.
        if self.ready.as_ref().is_some_and(|r| r.session == *session)
            || self.pane_showing(session, &selected, cx).is_some()
        {
            return;
        }
        self.fill_pane(id, session.clone(), selected, window, cx);
    }

    /// Unfocused pane `id` shows `c` of `session`, which it has already.
    fn fill_pane(
        &mut self,
        id: PaneId,
        session: Entity<WorkspaceSession>,
        c: domain::ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chat = self.new_chat(session.clone(), c.clone(), window, cx);
        chat.timeline
            .update(cx, |t, cx| t.set_pane_focused(false, cx));
        self.panes[&id].update(cx, |p, _| p.chat = Some(chat));
        self.hold_panes(None, window, cx);
        self.ask_canvas(session, c, cx);
    }

    /// The focused pane shows nothing yet and its session's selected
    /// conversation is in another pane: it waits for the next one opened
    /// instead of giving the focus away.
    pub(super) fn await_next_opened(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let elsewhere = self.shown(cx).is_unfilled()
            && (session.read(cx).selected())
                .is_some_and(|c| self.pane_showing(&session, c, cx).is_some());
        if !elsewhere {
            return;
        }
        let opens = session.read(cx).opens();
        self.in_pane(cx, |p, _| p.content = PaneContent::empty(opens));
        self.note_selection(session, true, cx);
    }

    /// `session` replaces the one the focused pane shows.
    pub(super) fn renews_shown(&self, session: &Entity<WorkspaceSession>, cx: &App) -> bool {
        let shown = self.shown(cx).session.as_ref();
        shown.is_some_and(|s| s != session && workspace_of(s, cx) == workspace_of(session, cx))
    }

    /// What pane `id` shows, for the session that replaces its own.
    pub(super) fn kept(&self, id: PaneId, cx: &App) -> Kept {
        let pane = self.panes[&id].read(cx);
        if let Some(chat) = &pane.chat {
            return Kept::Conversation(chat.conversation.clone());
        }
        match &pane.content {
            PaneContent::Thread { root, .. } => Kept::Thread(root.clone()),
            PaneContent::Empty { .. } => Kept::Nothing,
            PaneContent::Filled | PaneContent::Screen { .. } => Kept::Selected,
        }
    }

    /// Text the panes hold for a session that a new sign-in replaced goes to
    /// the new session, which was started before the old one saved it.
    pub(super) fn carry_drafts(&self, cx: &mut Context<Self>) {
        for old in self.pane_sessions(cx) {
            let new = self.workspaces.read(cx).session(&workspace_of(&old, cx));
            let Some(new) = new.filter(|new| *new != old) else {
                continue;
            };
            for (key, composer) in self.draft_composers(&old, cx) {
                let unsaved = composer.read(cx).unsaved_draft(cx);
                if unsaved.is_none() {
                    continue;
                }
                let text = old.update(cx, |s, cx| {
                    s.save_unsaved(key.clone(), unsaved, cx);
                    s.draft(&key)
                });
                let text = text.unwrap_or_else(|| domain::ComposedText::plain(""));
                new.update(cx, |s, cx| s.set_draft(key, text, cx));
            }
        }
    }

    /// An unfocused pane whose workspace was signed in to again shows what it
    /// had in the new session. `taken`: the focused pane is about to show the
    /// selected conversation.
    fn renew_pane(
        &mut self,
        id: PaneId,
        session: Entity<WorkspaceSession>,
        taken: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.panes[&id].clone();
        let kept = self.kept(id, cx);
        self.release_pane(&pane, cx);
        self.note_selection(session.clone(), true, cx);
        pane.update(cx, |p, _| p.show_session(session.clone()));
        let selected = session.read(cx).selected().cloned();
        let c = match kept {
            Kept::Conversation(c) => c,
            Kept::Thread(root) => {
                let opens = session.read(cx).opens();
                let thread = self.new_thread_pane(session, root.clone(), window, cx);
                pane.update(cx, |p, _| {
                    p.content = PaneContent::Thread { opens, root };
                    p.right = Some(RightPanel::Thread(thread));
                });
                return;
            }
            Kept::Selected => match &selected {
                Some(c) if !taken && self.pane_showing(&session, c, cx).is_none() => c.clone(),
                Some(_) => return self.leave_empty(&pane, &session, cx),
                // It takes the one the session opens.
                None => return,
            },
            Kept::Nothing => return self.leave_empty(&pane, &session, cx),
        };
        // The new session opened only the conversation the old one had
        // selected: this loads another one and leaves that one selected.
        if selected.as_ref() != Some(&c) {
            session.update(cx, |s, cx| {
                s.show_in_panes(Some(c.clone()), Vec::new(), cx);
                if selected.is_some() {
                    s.show_in_panes(selected, vec![c.clone()], cx);
                }
            });
        }
        self.fill_pane(id, session, c, window, cx);
    }

    /// `pane` shows nothing of `session` until something is opened in it.
    pub(super) fn leave_empty(
        &self,
        pane: &Entity<PaneView>,
        session: &Entity<WorkspaceSession>,
        cx: &mut Context<Self>,
    ) {
        let opens = session.read(cx).opens();
        pane.update(cx, |p, _| p.content = PaneContent::empty(opens));
    }

    /// The unfocused panes of a session that ended: closed when it was signed
    /// out, else they take the session a new sign-in started or wait for the
    /// next one. Returns the panes that took one.
    pub(super) fn drop_gone_panes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<PaneId> {
        let mut renewed = Vec::new();
        if !self.is_split() {
            return renewed;
        }
        let mut gone: Vec<PaneId> = self
            .tree
            .leaves()
            .filter(|id| *id != self.tree.focused())
            .filter(|id| {
                let Some(ws) = self.pane_workspace(*id, cx) else {
                    return false;
                };
                let w = self.workspaces.read(cx);
                match &self.panes[id].read(cx).session {
                    Some(session) => w.session(&ws).as_ref() != Some(session),
                    None => !w.accounts().iter().any(|a| a.key == ws),
                }
            })
            .collect();
        if gone.is_empty() {
            return renewed;
        }
        self.slides.end();
        // Conversations first: a pane that takes the selected one has to know
        // whether another pane shows it.
        gone.sort_by_key(|id| !matches!(self.kept(*id, cx), Kept::Conversation(_)));
        for id in gone {
            let ws = self.pane_workspace(id, cx);
            let session = ws.and_then(|ws| self.workspaces.read(cx).session(&ws));
            if let Some(session) = session {
                let taken = self.renews_shown(&session, cx)
                    && matches!(
                        self.kept(self.tree.focused(), cx),
                        Kept::Conversation(_) | Kept::Selected
                    );
                self.renew_pane(id, session, taken, window, cx);
                renewed.push(id);
                continue;
            }
            let ws = self.pane_workspace(id, cx).filter(|ws| {
                let w = self.workspaces.read(cx);
                w.accounts().iter().any(|a| a.key == *ws) && self.pane_waiting(ws, cx).is_none()
            });
            match ws {
                Some(ws) => self.empty_pane_for(id, ws, cx),
                None => self.remove_pane(id, cx),
            }
        }
        self.hold_panes(None, window, cx);
        cx.notify();
        renewed
    }

    /// Another main window with a pane that shows `c` of `key`.
    pub(super) fn other_window_showing(
        &self,
        key: &WorkspaceKey,
        c: &domain::ConversationId,
        cx: &App,
    ) -> Option<WindowHandle<RootView>> {
        self.workspaces
            .read(cx)
            .pane_window(key, c)
            .filter(|h| h.window_id() != self.window_id)
            .and_then(|h| h.downcast::<RootView>())
    }

    /// The pane of a split window that shows `c` of `key`.
    pub(super) fn pane_of(
        &self,
        key: &WorkspaceKey,
        c: &domain::ConversationId,
        cx: &App,
    ) -> Option<PaneId> {
        if !self.is_split() {
            return None;
        }
        self.tree.leaves().find(|id| {
            let shows = self.panes[id].read(cx).chat.as_ref();
            shows.is_some_and(|chat| chat.conversation == *c)
                && self
                    .pane_session(*id, cx)
                    .is_some_and(|s| workspace_of(&s, cx) == *key)
        })
    }

    /// Focuses the pane that shows `c` of `key`, keyboard included (else the
    /// pane it was in takes the focus back); `false` when none does.
    pub(super) fn focus_pane_showing(
        &mut self,
        key: &WorkspaceKey,
        c: &domain::ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = self.pane_of(key, c, cx) else {
            return false;
        };
        if id != self.tree.focused() {
            self.focus_split(id, window, cx);
            self.set_collection(None, cx);
            self.in_pane(cx, |p, _| p.pins = None);
            self.focus_shown(window, cx);
        }
        true
    }
}

/// Brings forward the pane, in any window, that shows `c` of `key`; `false`
/// when none does. Not to be called while a window is being updated.
pub(crate) fn reveal_pane(key: &WorkspaceKey, c: &domain::ConversationId, cx: &mut App) -> bool {
    let handle = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|w| w.0.read(cx).pane_window(key, c))
        .and_then(|h| h.downcast::<RootView>());
    handle.is_some_and(|handle| {
        handle
            .update(cx, |view, window, cx| {
                window.activate_window();
                view.focus_pane_showing(key, c, window, cx)
            })
            .unwrap_or(false)
    })
}
