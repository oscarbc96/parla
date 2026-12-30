//! Popping the focused pane out into its own window and taking a pop-out back
//! as a pane (`docs/design/split-panes.md`, "Pop a pane out and back").

use components::UnsavedDraft;
use domain::{ComposedText, DraftKey, MessageId};
use gpui::{App, Context, Window};

use super::{RightPanel, RootView};
use crate::session::WorkspaceSession;
use crate::split::pane::PaneContent;
use crate::split::{Axis, MAX_PANES, PaneId};
use crate::window_state::PopOutTarget;
use crate::workspaces::WorkspacesHandle;

impl RootView {
    /// The focused pane holds a conversation or a thread: it can pop out.
    pub(super) fn can_pop_out(&self, cx: &App) -> bool {
        if self.aggregate.is_some() || self.ready.is_none() {
            return false;
        }
        let pane = self.shown(cx);
        if pane.waiting.is_some() || pane.collection.is_some() {
            return false;
        }
        pane.chat.is_some()
            || matches!(pane.content, PaneContent::Thread { .. })
                && matches!(pane.right, Some(RightPanel::Thread(_)))
    }

    /// `pane::PopOut`: what the focused pane holds moves to a window of its
    /// own, and the pane closes. The only pane stays.
    pub(super) fn pop_out_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_pop_out(cx) {
            return;
        }
        let Some(ws) = self.account.clone() else {
            return;
        };
        let pane = self.shown(cx);
        let (target, top) = if let Some(chat) = &pane.chat {
            let target = PopOutTarget::conversation(ws, chat.conversation.clone());
            (target, chat.timeline.read(cx).top_message())
        } else if let Some(RightPanel::Thread(t)) = &pane.right {
            let panel = t.panel.read(cx);
            let root = panel.root();
            let target = PopOutTarget::thread(ws, root.conversation.clone(), root.ts.clone());
            (target, panel.top_message())
        } else {
            return;
        };
        crate::popout::open_scrolled(target, top, cx);
        if self.is_split() {
            self.slide_closed(self.tree.focused(), window, cx, RootView::close_pane);
        }
    }

    /// The unsent text of pane `id` whose draft is also open in a pop-out. The
    /// pop-out saves last, so the text has to join it: take this before the
    /// pane goes and hand it to [`join_popouts`] after.
    pub(super) fn popout_joins(&self, id: PaneId, cx: &App) -> Vec<PopOutJoin> {
        let (Some(session), Some(ws)) = (self.pane_session(id, cx), self.pane_workspace(id, cx))
        else {
            return Vec::new();
        };
        let Some(pane) = self.panes.get(&id).map(|p| p.read(cx)) else {
            return Vec::new();
        };
        let chat = pane
            .chat
            .as_ref()
            .map(|chat| PopOutTarget::conversation(ws.clone(), chat.conversation.clone()));
        let thread = match &pane.right {
            Some(RightPanel::Thread(t)) => {
                let root = t.panel.read(cx).root();
                let (conversation, ts) = (root.conversation.clone(), root.ts.clone());
                Some(PopOutTarget::thread(ws.clone(), conversation, ts))
            }
            _ => None,
        };
        chat.into_iter()
            .chain(thread)
            .filter(|target| crate::popout::find(target, cx).is_some())
            .filter_map(|target| {
                let (here, own) = self.unsent_here(&session, &target.draft_key(), cx);
                (!here.text.trim().is_empty()).then_some((target, here, own))
            })
            .collect()
    }

    /// What is unsent for `key` here, and whether a composer of this window
    /// holds it unsaved; else it is the stored draft, in its stored form.
    fn unsent_here(
        &self,
        session: &gpui::Entity<WorkspaceSession>,
        key: &DraftKey,
        cx: &App,
    ) -> (ComposedText, bool) {
        let typed = self
            .composers_of(session, key, cx)
            .iter()
            .find_map(|c| c.read(cx).unsaved_draft(cx));
        match typed {
            Some(typed) => (typed.text, true),
            None => (session.read(cx).draft(key).unwrap_or_default(), false),
        }
    }

    /// Shows the content of the pop-out `target`: in the pane that has it
    /// already, else with `beside` in a new pane right of the focused one, or
    /// in the focused one when no other fits, else in the only pane. `typed`
    /// is the pop-out's unsent text. `false`
    /// when this window cannot take it, which leaves the pop-out open.
    fn take_content(
        &mut self,
        target: &PopOutTarget,
        top: Option<MessageId>,
        beside: bool,
        typed: Option<UnsavedDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let session = self.workspaces.read(cx).session(target.workspace());
        let Some(session) = session else {
            return false;
        };
        let (conversation, root) = match target {
            PopOutTarget::Conversation { id, .. } => (id.clone(), None),
            PopOutTarget::Thread {
                conversation, root, ..
            } => {
                let id = MessageId {
                    conversation: conversation.clone(),
                    ts: root.clone(),
                };
                (conversation.clone(), Some(id))
            }
        };
        if let Some(typed) = typed {
            self.merge_draft(&session, target.draft_key(), typed, cx);
        }
        self.close_aggregate(window, cx);
        if self.switcher.is_some() {
            self.close_quick_switcher(window, cx);
        }
        let holder = match &root {
            Some(root) => self.pane_with_thread(&session, root, cx),
            None => self.pane_with_conversation(&session, &conversation, cx),
        };
        if let Some(id) = holder {
            if id != self.tree.focused() {
                self.focus_split(id, window, cx);
            }
            // A screen, the pins or a panel over the conversation give way.
            self.set_collection(None, cx);
            self.in_pane(cx, |p, _| p.pins = None);
            if root.is_none() {
                self.uncover(window, cx);
            }
            self.focus_shown(window, cx);
            return true;
        }
        if beside && !self.open_pane_for(&session, window, cx) {
            return false;
        }
        match &root {
            Some(root) => {
                // Held over the move, so its replies are not loaded again.
                session.update(cx, |s, cx| s.open_thread(root.clone(), cx));
                self.open_thread_panel(root.clone(), window, cx);
            }
            None => session.update(cx, |s, cx| s.open(conversation.clone(), cx)),
        }
        // The pane fills once the session has told this window.
        cx.defer_in(window, move |this, window, cx| {
            // The panel takes its own hold in a deferred call, and the pop-out
            // lets go of its hold before that: ours is released only now.
            if let Some(root) = &root {
                session.update(cx, |s, cx| s.close_thread(root.clone(), cx));
            }
            if let Some(top) = top {
                this.scroll_taken(top, root.is_some(), cx);
            }
            this.focus_shown(window, cx);
        });
        cx.notify();
        true
    }

    /// The pop-out's unsent text joins what is unsent for `key` here: neither
    /// is lost. A pop-out that started from that text replaces it.
    fn merge_draft(
        &mut self,
        session: &gpui::Entity<WorkspaceSession>,
        key: DraftKey,
        typed: UnsavedDraft,
        cx: &mut Context<Self>,
    ) {
        let (here, own) = self.unsent_here(session, &key, cx);
        let both = merged(&here, own, typed);
        for composer in self.composers_of(session, &key, cx) {
            composer.update(cx, |c, cx| c.take_remote_edit(&here, &both, cx));
        }
        session.update(cx, |s, cx| s.set_draft(key, both, cx));
    }

    /// Puts `top` back at the top of the focused pane's timeline or thread.
    fn scroll_taken(&mut self, top: MessageId, thread: bool, cx: &mut Context<Self>) {
        if thread {
            if let Some(panel) = self.thread_panel(cx).cloned() {
                panel.update(cx, |p, cx| p.scroll_to_top_message(top, cx));
            }
        } else if let Some(chat) = &self.shown(cx).chat
            && chat.conversation == top.conversation
        {
            let timeline = chat.timeline.clone();
            timeline.update(cx, |t, cx| t.scroll_to_top_message(top, cx));
        }
    }

    /// An empty focused pane for `session`: a new one on the right, or the
    /// focused one without what it showed, at the pane limit or when it is too
    /// narrow to split.
    fn open_pane_for(
        &mut self,
        session: &gpui::Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.ready.is_none() {
            return false;
        }
        let full = self.panes.len() >= MAX_PANES;
        if !full && self.has_room(Axis::Row, window, cx) {
            self.add_pane(Axis::Row, window, cx);
            // A pane of another workspace takes that workspace.
            if self.shown(cx).session.as_ref() != Some(session) {
                self.in_pane(cx, |p, _| p.show_session(session.clone()));
            }
        } else {
            let joins = self.popout_joins(self.tree.focused(), cx);
            let pane = self.pane().clone();
            self.release_pane(&pane, cx);
            join_popouts(joins, cx);
            pane.update(cx, |p, _| p.show_session(session.clone()));
            // Into this window: the active one is the pop-out, which closes.
            let text = if full {
                t!(cx, "pane-replaced")
            } else {
                t!(cx, "pane-replaced-no-room")
            }
            .into_owned();
            let toast = components::Toast::new(components::ToastKind::Info, text);
            components::Toasts::host(window, cx).update(cx, |s, cx| s.push(toast, cx));
        }
        let opens = session.read(cx).opens();
        self.in_pane(cx, |p, _| p.content = PaneContent::empty(opens));
        self.enter_pane(false, window, cx);
        self.deselect_closed(cx);
        true
    }
}

/// What [`RootView::popout_joins`] found: the pop-out, the text, and whether a
/// composer of this window holds it unsaved.
pub(super) type PopOutJoin = (PopOutTarget, ComposedText, bool);

/// Over what letting go of the pane just stored.
pub(super) fn join_popouts(joins: Vec<PopOutJoin>, cx: &mut App) {
    for (target, here, own) in joins {
        crate::popout::join_draft(&target, here, own, cx);
    }
}

/// Move Back: the content of the pop-out of `target` goes to a main window,
/// which opens when there is none, and the pop-out closes. `top` is the
/// message at the top of the pop-out.
pub(crate) fn take_back(target: PopOutTarget, top: Option<MessageId>, cx: &mut App) {
    let Some(workspaces) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) else {
        return;
    };
    let main = {
        let w = workspaces.read(cx);
        // The window that shows the workspace already, else the one in front.
        w.window_showing(target.workspace())
            .or_else(|| w.front_window())
    };
    let Some(main) = main.and_then(|h| h.downcast::<RootView>()) else {
        let ws = target.workspace().clone();
        crate::main_window::open_new_then(Some(ws), cx, move |opened, cx| {
            if let Some(opened) = opened {
                give(opened, target, top, false, cx);
            }
        });
        return;
    };
    give(main, target, top, true, cx);
}

/// `here`, a blank line, then the pop-out's text; only one of them when the
/// other is blank or the same. A `here` that is not `own` is the stored draft:
/// when the pop-out started from it, the pop-out's text replaces it.
pub(crate) fn merged(here: &ComposedText, own: bool, typed: UnsavedDraft) -> ComposedText {
    let blank = |t: &ComposedText| t.text.trim().is_empty();
    let there = typed.text;
    if blank(here) || (!own && *here == typed.replaces) || *here == there {
        return there;
    }
    if blank(&there) {
        return here.clone();
    }
    let text = format!("{}\n\n{}", here.text, there.text);
    let shift = here.text.len() + 2;
    let mut spans = here.spans.clone();
    spans.extend(there.spans.into_iter().map(|mut s| {
        s.range = s.range.start + shift..s.range.end + shift;
        s
    }));
    ComposedText::new(&text, spans)
}

fn give(
    main: gpui::WindowHandle<RootView>,
    target: PopOutTarget,
    top: Option<MessageId>,
    beside: bool,
    cx: &mut App,
) {
    let typed = crate::popout::unsaved_draft(&target, cx);
    let taken = main
        .update(cx, |view, window, cx| {
            let taken = view.take_content(&target, top, beside, typed, window, cx);
            if taken {
                window.activate_window();
            }
            taken
        })
        .unwrap_or(false);
    if taken {
        cx.activate(true);
        crate::popout::draft_handed_over(&target, cx);
        crate::popout::close(&target, cx);
    }
}
