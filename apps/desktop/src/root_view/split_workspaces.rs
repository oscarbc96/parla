//! Panes of several workspaces in one window (`docs/design/split-panes.md`).
//! The window's workspace is its focused pane's: the sidebar, the rail and
//! the menus follow the focus. Every other pane reads and writes with its
//! own session.

use gpui::{App, Context, Entity, Subscription, Window, WindowHandle};
use settings::WorkspaceKey;

use super::{Phase, RootView};
use crate::session::{SessionEvent, WorkspaceSession};
use crate::split::PaneId;
use crate::workspaces::WorkspacesHandle;

/// What is heard from a session that only unfocused panes show.
pub(super) struct Beside {
    session: Entity<WorkspaceSession>,
    _subs: [Subscription; 2],
}

fn workspace_of(session: &Entity<WorkspaceSession>, cx: &App) -> WorkspaceKey {
    session.read(cx).state().workspace.clone()
}

impl RootView {
    /// The session of pane `id`: its own, else the window's.
    pub(super) fn pane_session(&self, id: PaneId, cx: &App) -> Option<Entity<WorkspaceSession>> {
        let own = self.panes.get(&id).and_then(|p| p.read(cx).session.clone());
        own.or_else(|| self.ready.as_ref().map(|r| r.session.clone()))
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
                && (pane.chat.is_some() || pane.collection.is_some())
        })
    }

    /// The focus came to a pane of another workspace: the window's sidebar and
    /// workspace follow it. The panes stay as they are.
    pub(super) fn follow_pane_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.pane_session(self.tree.focused(), cx) else {
            return;
        };
        if self.ready.as_ref().is_some_and(|r| r.session == session) {
            return;
        }
        // An admin dialog acts on the workspace it opened in.
        self.admin = None;
        self.app_form = None;
        let ws = workspace_of(&session, cx);
        self.ready = Some(self.make_ready(session, window, cx));
        self.account = Some(ws.clone());
        self.phase = Phase::Ready;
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
                    let session = self.pane_session(id, cx)?;
                    let chat = self.panes.get(&id)?.read(cx).chat.as_ref();
                    Some((
                        workspace_of(&session, cx),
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
        let repaint = cx.observe(session, |_, _, cx| cx.notify());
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

    /// Closes the unfocused panes of a session that ended (signed out, or
    /// signed in again, which starts a new one).
    pub(super) fn drop_gone_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_split() {
            return;
        }
        let gone: Vec<PaneId> = self
            .tree
            .leaves()
            .filter(|id| *id != self.tree.focused())
            .filter(|id| {
                let Some(session) = self.panes[id].read(cx).session.clone() else {
                    return false;
                };
                let ws = workspace_of(&session, cx);
                self.workspaces.read(cx).session(&ws) != Some(session)
            })
            .collect();
        if gone.is_empty() {
            return;
        }
        for id in gone {
            self.remove_pane(id, cx);
        }
        self.hold_panes(None, window, cx);
        cx.notify();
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
