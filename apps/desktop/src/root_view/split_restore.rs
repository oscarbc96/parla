//! A split window's panes across restarts (`docs/design/split-panes.md`,
//! "Persistence"): what is saved of them, and how they come back one by one as
//! their workspaces and conversations are known.

use std::collections::BTreeMap;

use components::SidebarView;
use domain::MessageId;
use gpui::{AppContext as _, Context, Window};

use super::{RightPanel, RootView};
use crate::split::PaneId;
use crate::split::pane::{PaneContent, PaneView};
use crate::split::saved::{self, SavedPane, SavedPanes, Shows};

impl RootView {
    /// Tells the window file what the panes show, when that changed. A window
    /// with one pane saves none.
    pub(super) fn save_panes(&mut self, cx: &mut Context<Self>) {
        let now = self.panes_snapshot(cx);
        if now == self.saved_panes {
            return;
        }
        let value = now.as_ref().and_then(saved::to_json);
        self.saved_panes = now;
        crate::window_state::set_panes(self.window_id, value, cx);
    }

    fn panes_snapshot(&self, cx: &Context<Self>) -> Option<SavedPanes> {
        if !self.is_split() {
            return None;
        }
        let mut panes = BTreeMap::new();
        for id in self.tree.leaves() {
            let pane = self.panes[&id].read(cx);
            // Still to come back: saved as it was.
            if let Some(saved) = &pane.restore {
                panes.insert(id, saved.clone());
                continue;
            }
            let Some(ws) = self.pane_workspace(id, cx).or_else(|| self.account.clone()) else {
                continue;
            };
            let screen = pane.collection.as_ref().and_then(|c| c.kind.sidebar_view());
            let shows = match (screen, &pane.chat, &pane.right) {
                (Some(view), ..) => Shows::Screen(view),
                (None, Some(chat), _) => Shows::Conversation(chat.conversation.clone()),
                (None, None, Some(RightPanel::Thread(t))) => {
                    let root = t.panel.read(cx).root();
                    Shows::Thread {
                        conversation: root.conversation.clone(),
                        root: root.ts.clone(),
                    }
                }
                _ => Shows::Empty,
            };
            panes.insert(id, SavedPane { ws, shows });
        }
        Some((self.tree.clone(), panes))
    }

    /// Builds the saved panes at launch, before anything is shown. Unreadable
    /// or single-pane values leave the window as it is.
    pub(crate) fn restore_panes(
        &mut self,
        value: &serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((tree, mut contents)) = saved::from_json(value) else {
            return;
        };
        let Some(window_ws) = self.account.clone() else {
            return;
        };
        if self.is_split() || tree.leaves().count() < 2 {
            return;
        }
        let Some(first) = self.panes.remove(&self.tree.focused()) else {
            return;
        };
        self.tree = tree;
        let focused = self.tree.focused();
        let leaves: Vec<PaneId> = self.tree.leaves().collect();
        self.panes.insert(focused, first);
        for id in leaves {
            if id != focused {
                self.panes.insert(id, cx.new(PaneView::new));
            }
            let w = self.workspaces.read(cx);
            // A removed workspace leaves an empty pane of the window's own.
            let saved = contents
                .remove(&id)
                .filter(|p| w.accounts().iter().any(|a| a.key == p.ws))
                .unwrap_or_else(|| SavedPane {
                    ws: window_ws.clone(),
                    shows: Shows::Empty,
                });
            let session = w.session(&saved.ws);
            self.panes[&id].update(cx, |p, cx| {
                match session {
                    Some(session) => {
                        let opens = session.read(cx).opens();
                        p.show_session(session);
                        p.content = PaneContent::empty(opens);
                    }
                    None => p.wait_for(saved.ws.clone()),
                }
                p.restore = Some(saved);
            });
            self.watch_pane(id, window, cx);
        }
        self.follow_pane_session(window, cx);
        self.apply_restores(window, cx);
        self.hold_panes(None, window, cx);
        self.follow_focused_pane(cx);
        self.focus_shown(window, cx);
        cx.notify();
    }

    /// Fills the panes still to come back whose workspace has its session and
    /// whose conversation is known by now.
    pub(super) fn apply_restores(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending: Vec<(PaneId, SavedPane)> = self
            .tree
            .leaves()
            .filter_map(|id| Some((id, self.panes[&id].read(cx).restore.clone()?)))
            .collect();
        // A pane that fills late never moves the keyboard: only the focused
        // one takes it, and only while nothing else has it.
        let keyboard = window.focused(cx);
        let idle = keyboard
            .as_ref()
            .is_none_or(|h| *h == self.focus || *h == self.shown(cx).focus);
        let mut filled = false;
        let mut focused_filled = false;
        for (id, saved) in pending {
            let done = self.apply_restore(id, saved, window, cx);
            filled |= done;
            focused_filled |= done && id == self.tree.focused();
        }
        if filled {
            self.hold_panes(None, window, cx);
            self.follow_focused_pane(cx);
            cx.notify();
        }
        match keyboard {
            Some(handle) if !(idle && focused_filled) => window.focus(&handle, cx),
            _ if focused_filled => self.focus_shown(window, cx),
            _ => {}
        }
    }

    /// True when the pane got its content.
    fn apply_restore(
        &mut self,
        id: PaneId,
        saved: SavedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let pane = self.panes[&id].clone();
        let shown = pane.read(cx);
        let (untouched, waiting) = (shown.is_empty(), shown.waiting.is_some());
        // Something else was put there meanwhile: that stays.
        if !untouched || self.pane_workspace(id, cx).as_ref() != Some(&saved.ws) {
            pane.update(cx, |p, _| p.restore = None);
            return false;
        }
        let focused = id == self.tree.focused();
        let Some(session) = self.workspaces.read(cx).session(&saved.ws) else {
            return false;
        };
        session.update(cx, |s, _| s.forget_last_open());
        if waiting || pane.read(cx).session.as_ref() != Some(&session) {
            // The focused pane takes a new session with the window's chrome.
            if focused {
                return false;
            }
            self.note_selection(session.clone(), true, cx);
            pane.update(cx, |p, _| p.show_session(session.clone()));
            // Listens to it, so the pane fills once its conversations are in.
            self.hold_panes(None, window, cx);
        }
        let opens = session.read(cx).opens();
        pane.update(cx, |p, _| p.content = PaneContent::empty(opens));
        let conversation = match &saved.shows {
            Shows::Conversation(c)
            | Shows::Thread {
                conversation: c, ..
            } => match session.read(cx).knows(c) {
                Some(true) => Some(c.clone()),
                Some(false) => None,
                None => return false,
            },
            Shows::Screen(_) | Shows::Empty => None,
        };
        pane.update(cx, |p, _| p.restore = None);
        match (saved.shows, conversation) {
            (Shows::Screen(view), _) => {
                self.in_restored_pane(id, window, cx, |this, window, cx| {
                    this.restore_screen(view, window, cx)
                });
            }
            (Shows::Thread { root, .. }, Some(conversation)) => {
                let root = MessageId {
                    conversation,
                    ts: root,
                };
                self.in_restored_pane(id, window, cx, |this, window, cx| {
                    this.open_thread_panel(root, window, cx)
                });
            }
            (Shows::Conversation(_), Some(c)) => {
                // One conversation is on screen once.
                if self.pane_showing(&session, &c, cx).is_some() {
                    return true;
                }
                pane.update(cx, |p, _| p.content = PaneContent::Filled);
                if focused {
                    self.note_selection(session.clone(), false, cx);
                    session.update(cx, |s, cx| s.reopen(c, cx));
                    self.sync_chat(window, cx);
                } else {
                    let chat = self.new_chat(session.clone(), c.clone(), window, cx);
                    chat.timeline
                        .update(cx, |t, cx| t.set_pane_focused(false, cx));
                    pane.update(cx, |p, _| p.chat = Some(chat));
                    self.ask_canvas(session, c, cx);
                }
            }
            _ => {}
        }
        true
    }

    /// Runs `f` as if pane `id` had the focus, then gives it back.
    fn in_restored_pane(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        let back = self.tree.focused();
        if id == back {
            return f(self, window, cx);
        }
        let Some(session) = self.pane_session(id, cx) else {
            return;
        };
        let ready = self.make_ready(session, window, cx);
        let was = self.ready.replace(ready);
        let zoomed = self.tree.zoomed();
        self.tree.focus(id);
        // Not a visit of the user's: the history keeps what it had.
        let history = std::mem::take(&mut self.nav);
        let session = self.ready.as_ref().map(|r| r.session.clone());
        let set_held = |held: bool, cx: &mut Context<Self>| {
            if let Some(session) = &session {
                session.update(cx, |s, _| s.opens_held = held);
            }
        };
        set_held(true, cx);
        f(self, window, cx);
        set_held(false, cx);
        self.nav = history;
        self.tree.focus(back);
        if zoomed == Some(back) && self.tree.zoomed().is_none() {
            self.tree.toggle_zoom();
        }
        self.ready = was;
    }

    fn restore_screen(&mut self, view: SidebarView, window: &mut Window, cx: &mut Context<Self>) {
        match view {
            SidebarView::Threads => self.open_collection(true, window, cx),
            SidebarView::Later => self.open_collection(false, window, cx),
            SidebarView::Scheduled => self.open_scheduled(window, cx),
            SidebarView::Reminders => self.open_reminders(window, cx),
            SidebarView::Drafts => self.open_drafts(window, cx),
            SidebarView::People => self.open_people(window, cx),
            SidebarView::Files => self.open_files(window, cx),
        }
    }
}
