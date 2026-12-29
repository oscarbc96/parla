//! The split window (`docs/design/split-panes.md`): split, close, focus and
//! the grid of panes. With one pane nothing here runs while drawing.
//!
//! The focused pane follows the session's selected conversation; the others
//! keep theirs loaded for as long as they show it (`hold_panes`). Moving the
//! focus, splitting and closing read nothing: only the focused timeline says
//! what the user sees.

use components::{SwitchItem, SwitchTarget};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use themes::ActiveTheme as _;
use themes::metrics as m;

use super::{Pane, RightPanel, RootView, leave_composer, replace_collection};
use crate::actions::pane;
use crate::session::WorkspaceSession;
use crate::split::pane::{PaneContent, PaneView};
use crate::split::{Axis, Closed, Dir, MAX_PANES, Node, PaneId, Rect, Rects};

/// The most conversations an empty pane lists.
const RECENT_ROWS: usize = 6;

/// Registers the `pane::*` actions once for the app, so the root view's render
/// does not pay a listener for each per frame (see
/// [`super::register_actions`]).
pub(super) fn register_actions(cx: &mut App) {
    /// Runs `f` on the main window in front once the action has returned.
    /// False when another window is in front (Settings, a pop-out): it has no
    /// panes. With none active (headless tests) the first main window.
    fn root(
        cx: &mut App,
        f: impl FnOnce(&mut RootView, &mut Window, &mut Context<RootView>) + 'static,
    ) -> bool {
        let root = match cx.active_window() {
            Some(w) => w.downcast::<RootView>(),
            None => cx.windows().iter().find_map(|w| w.downcast::<RootView>()),
        };
        let Some(root) = root else {
            return false;
        };
        cx.defer(move |cx| {
            let _ = root.update(cx, f);
        });
        true
    }
    /// The key goes on to the focused view of a window without panes.
    fn or_pass(handled: bool, cx: &mut App) {
        if !handled {
            cx.propagate();
        }
    }
    fn split(axis: Axis, cx: &mut App) {
        let handled = root(cx, move |this, window, cx| {
            this.split_pane(axis, window, cx)
        });
        or_pass(handled, cx);
    }
    fn focus(dir: Dir, cx: &mut App) {
        let handled = root(cx, move |this, window, cx| {
            this.focus_towards(dir, window, cx)
        });
        or_pass(handled, cx);
    }
    cx.on_action(|_: &pane::SplitRight, cx| split(Axis::Row, cx));
    cx.on_action(|_: &pane::SplitDown, cx| split(Axis::Column, cx));
    cx.on_action(|_: &pane::FocusLeft, cx| focus(Dir::Left, cx));
    cx.on_action(|_: &pane::FocusRight, cx| focus(Dir::Right, cx));
    cx.on_action(|_: &pane::FocusUp, cx| focus(Dir::Up, cx));
    cx.on_action(|_: &pane::FocusDown, cx| focus(Dir::Down, cx));
    // Any other window closes.
    cx.on_action(|_: &pane::Close, cx| {
        if !root(cx, |this, window, cx| this.close_pane(window, cx)) {
            crate::menus::close_window(cx);
        }
    });
}

impl RootView {
    /// The window is split into two panes or more.
    pub(super) fn is_split(&self) -> bool {
        self.panes.len() > 1
    }

    /// The space the panes share: the window without the rail and the sidebar.
    pub(super) fn panes_area(&self, window: &Window, cx: &App) -> Rect {
        let viewport = window.viewport_size();
        let sidebar = self
            .sidebar_now(cx)
            .shown(viewport.width, self.sidebar_reserved(cx));
        Rect {
            x: 0.0,
            y: 0.0,
            width: f32::from(viewport.width - m::layout_rail() - sidebar),
            height: f32::from(viewport.height),
        }
    }

    pub(super) fn pane_rects(&self, window: &Window, cx: &App) -> Rects {
        self.tree.layout(self.panes_area(window, cx))
    }

    /// The other pane that shows conversation `c`.
    pub(super) fn pane_showing(&self, c: &domain::ConversationId, cx: &App) -> Option<PaneId> {
        self.panes.iter().find_map(|(id, pane)| {
            let shown = pane.read(cx).chat.as_ref()?;
            (*id != self.tree.focused() && shown.conversation == *c).then_some(*id)
        })
    }

    fn notice(&self, text: String, cx: &mut Context<Self>) {
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Info, text),
        );
    }

    /// Splits the focused pane: an empty one with the switcher opens beside or
    /// below it.
    pub(super) fn split_pane(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_split(axis, window, cx) {
            return;
        }
        self.add_pane(axis, window, cx);
        self.open_quick_switcher(window, cx);
        self.remember_recent(cx);
        cx.notify();
    }

    /// Whether the focused pane can split; says why when the user can tell.
    pub(super) fn can_split(&self, axis: Axis, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.ready.is_none() || self.aggregate.is_some() {
            return false;
        }
        if self.panes.len() >= MAX_PANES {
            let text = t!(cx, "pane-limit", count = MAX_PANES).into_owned();
            self.notice(text, cx);
            return false;
        }
        let room = self
            .pane_rects(window, cx)
            .get(&self.tree.focused())
            .is_some_and(|r| match axis {
                Axis::Row => r.width / 2.0 >= f32::from(m::LAYOUT_TIMELINE_MIN),
                Axis::Column => r.height / 2.0 >= f32::from(m::LAYOUT_SPLIT_MIN_HEIGHT),
            });
        if !room {
            let text = t!(cx, "pane-no-room").into_owned();
            self.notice(text, cx);
        }
        room
    }

    /// An empty pane beside or below the focused one, with the focus. The
    /// caller has checked [`can_split`](Self::can_split).
    pub(super) fn add_pane(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        if self.switcher.is_some() {
            self.close_quick_switcher(window, cx);
        }
        self.watch_pane(self.tree.focused(), window, cx);
        let left = self.shown(cx).chat.as_ref().map(|c| c.timeline.clone());
        let Ok(id) = self.tree.split(axis) else {
            return;
        };
        if let Some(timeline) = left {
            timeline.update(cx, |t, cx| t.set_pane_focused(false, cx));
        }
        let opens = session.read(cx).opens();
        let pane = cx.new(|cx| {
            let mut pane = PaneView::new(cx);
            pane.show_session(session);
            pane.content = PaneContent::Empty {
                opens,
                recent: Vec::new(),
            };
            pane
        });
        let focus = pane.read(cx).focus.clone();
        self.panes.insert(id, pane);
        self.hold_panes(None, cx);
        self.watch_pane(id, window, cx);
        self.follow_focused_pane(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Whether a switcher pick put in a new pane fills it: a conversation of
    /// this window's workspace that no pane shows yet. Anything else is taken
    /// as a plain pick (a shown one focuses its pane).
    pub(super) fn opens_a_pane(&self, item: &SwitchItem, cx: &App) -> bool {
        let workspaces = self.workspaces.read(cx);
        if self.aggregate.is_some() || workspaces.shown_in(self.window_id) != Some(&item.workspace)
        {
            return false;
        }
        let Some(session) = workspaces.session(&item.workspace) else {
            return false;
        };
        let state = session.read(cx).state();
        let conversation = match &item.target {
            SwitchTarget::Conversation(c) => c.clone(),
            SwitchTarget::Thread(root) => root.conversation.clone(),
            SwitchTarget::Person(u) => {
                let dm = state.conversations.values().find(|c| {
                    c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(u)
                });
                match dm {
                    Some(dm) => dm.id.clone(),
                    // Without one, only a started direct message fills a pane.
                    None => return state.caps.open_direct,
                }
            }
            SwitchTarget::File(_) | SwitchTarget::NewGroup | SwitchTarget::Go(_) => return false,
        };
        !self
            .panes
            .values()
            .any(|p| (p.read(cx).chat.as_ref()).is_some_and(|c| c.conversation == conversation))
    }

    /// A thread opened in an empty pane whose conversation another pane shows
    /// stays here on its own: one conversation is never on screen twice.
    pub(super) fn keep_thread_here(&mut self, c: &domain::ConversationId, cx: &mut Context<Self>) {
        if self.pane_showing(c, cx).is_none() {
            return;
        }
        let Some(opens) = self.session().map(|s| s.read(cx).opens()) else {
            return;
        };
        self.in_pane(cx, |p, _| {
            if let PaneContent::Empty { opens: seen, .. } = &mut p.content {
                *seen = opens;
            }
        });
    }

    /// Keeps what the switcher offers first on the empty pane it opened for.
    fn remember_recent(&mut self, cx: &mut Context<Self>) {
        let items = self.scoped_switch_items(components::SwitchScope::All, cx);
        let first: Vec<SwitchItem> =
            components::quick_switcher::rank(&items, "", &self.nav.recent())
                .into_iter()
                .filter_map(|i| items.get(i))
                .filter(|i| matches!(i.target, SwitchTarget::Conversation(_)))
                .take(RECENT_ROWS)
                .cloned()
                .collect();
        self.in_pane(cx, |p, _| {
            if let PaneContent::Empty { recent, .. } = &mut p.content {
                *recent = first;
            }
        });
    }

    /// Follows the keyboard into pane `id`.
    fn watch_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&id).cloned() else {
            return;
        };
        if pane.read(cx).focus_in.is_some() {
            return;
        }
        let focus = pane.read(cx).focus.clone();
        let sub = cx.on_focus_in(&focus, window, move |this, window, cx| {
            this.focus_split(id, window, cx)
        });
        pane.update(cx, |p, _| p.focus_in = Some(sub));
    }

    /// Makes `id` the focused pane, without moving the keyboard.
    pub(super) fn focus_split(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.move_focus(id, false, window, cx);
    }

    /// The conversation just opened is on screen in pane `id`: that pane takes
    /// the focus and the keyboard, and shows it over any screen it had.
    pub(super) fn focus_opened(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        // MUTATION: an already shown conversation does not focus its pane.
        if self.panes.contains_key(&id) {
            return;
        }
        self.move_focus(id, true, window, cx);
        self.set_collection(None, cx);
        self.in_pane(cx, |p, _| p.pins = None);
        self.focus_shown(window, cx);
    }

    /// `opened`: the session opened the pane's conversation already.
    fn move_focus(
        &mut self,
        id: PaneId,
        opened: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if id == self.tree.focused() || !self.panes.contains_key(&id) {
            return;
        }
        let left = self.shown(cx).chat.as_ref().map(|c| c.timeline.clone());
        self.tree.focus(id);
        if let Some(timeline) = left {
            timeline.update(cx, |t, cx| t.set_pane_focused(false, cx));
        }
        self.enter_pane(opened, window, cx);
    }

    /// Tells the session whether its selected conversation is out of the
    /// focused pane (which is empty, or has a thread or a screen alone): then
    /// it is not what the user looks at.
    pub(super) fn note_selection(
        &self,
        session: Entity<WorkspaceSession>,
        beside: bool,
        cx: &mut Context<Self>,
    ) {
        session.update(cx, |s, _| s.set_selected_beside(beside));
    }

    /// The session and the sidebar follow what the focused pane shows.
    fn follow_focused_pane(&self, cx: &mut Context<Self>) {
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        let pane = self.shown(cx);
        let beside = pane.chat.is_none();
        let view = pane.collection.as_ref().and_then(|c| c.kind.sidebar_view());
        self.note_selection(ready.session.clone(), beside, cx);
        ready.sidebar.update(cx, |s, cx| s.set_open_view(view, cx));
    }

    /// The focused pane lost its conversation with no other to show: in a
    /// split window it is an empty pane from now on.
    pub(super) fn empty_when_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_split() {
            return;
        }
        let Some(opens) = self.session().map(|s| s.read(cx).opens()) else {
            return;
        };
        self.in_pane(cx, |p, _| {
            p.content = PaneContent::Empty {
                opens,
                recent: Vec::new(),
            }
        });
        self.follow_focused_pane(cx);
        self.focus_shown(window, cx);
    }

    /// Conversations left, archived or deleted: the panes without the focus
    /// that show one become empty, as the focused one moves on.
    pub(super) fn conversations_closed(
        &mut self,
        gone: &[domain::ConversationId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_split() {
            return;
        }
        // The session opened the next one: the focused pane takes it first.
        self.sync_chat(window, cx);
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        for c in gone {
            let Some(pane) = self
                .pane_showing(c, cx)
                .and_then(|id| self.panes.get(&id).cloned())
            else {
                continue;
            };
            self.release_pane(&pane, cx);
            let opens = session.read(cx).opens();
            pane.update(cx, |p, cx| {
                p.chat = None;
                p.pins = None;
                p.content = PaneContent::Empty {
                    opens,
                    recent: Vec::new(),
                };
                cx.notify();
            });
        }
        self.hold_panes(None, cx);
        self.follow_focused_pane(cx);
        cx.notify();
    }

    /// Tells the session what the panes without the focus show, which stays
    /// loaded until the next call, and which conversation the focus went to.
    fn hold_panes(&self, entered: Option<domain::ConversationId>, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let beside = self
            .panes
            .iter()
            .filter(|(id, _)| **id != self.tree.focused())
            .filter_map(|(_, p)| Some(p.read(cx).chat.as_ref()?.conversation.clone()))
            .collect();
        session.update(cx, |s, cx| s.show_in_panes(entered, beside, cx));
    }

    /// The focused pane changed: its conversation becomes the selected one and
    /// the other panes' stay loaded. Neither reads anything: the timeline
    /// reports what is seen once it has the focus.
    fn enter_pane(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let entered = self
            .shown(cx)
            .chat
            .as_ref()
            .map(|c| (c.conversation.clone(), c.timeline.clone()));
        let (conversation, timeline) = entered.unzip();
        self.hold_panes(conversation.filter(|_| !opened), cx);
        if let Some(timeline) = timeline {
            timeline.update(cx, |t, cx| t.set_pane_focused(true, cx));
        }
        let opens = session.read(cx).opens();
        self.in_pane(cx, |p, _| {
            if let PaneContent::Empty { opens: seen, .. } = &mut p.content {
                *seen = opens;
            }
        });
        self.follow_focused_pane(cx);
        self.sync_chat(window, cx);
        cx.notify();
    }

    /// Moves the keyboard into the focused pane: its screen, composer or, with
    /// neither, the pane itself.
    pub(super) fn focus_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown(cx).collection.is_some() {
            self.focus_collection(window, cx);
            return;
        }
        let focus = match &self.shown(cx).chat {
            Some(chat) => chat.composer.read(cx).focus_handle(cx),
            None => self
                .right_panel_focus(cx)
                .unwrap_or_else(|| self.shown(cx).focus.clone()),
        };
        window.focus(&focus, cx);
    }

    /// `pane::Focus*`: the pane facing the focused one in `dir`. Nothing while
    /// a view over all workspaces hides the panes.
    pub(super) fn focus_towards(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        if self.aggregate.is_some() {
            return;
        }
        let rects = self.pane_rects(window, cx);
        let Some(id) = self.tree.neighbour(self.tree.focused(), dir, &rects) else {
            return;
        };
        self.focus_split(id, window, cx);
        self.focus_shown(window, cx);
    }

    /// Empties a pane that is about to go: drafts are kept, panels closed.
    fn release_pane(&mut self, pane: &Entity<PaneView>, cx: &mut Context<Self>) {
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        if let Some(chat) = &pane.read(cx).chat {
            let key = domain::DraftKey {
                conversation: chat.conversation.clone(),
                thread: None,
            };
            let composer = chat.composer.clone();
            leave_composer(&ready.session, &composer, key, cx);
        }
        pane.update(cx, |p, cx| {
            p.close_right(cx);
            replace_collection(&mut p.collection, &ready.session, &ready.sidebar, None, cx);
        });
    }

    /// Drops pane `id` from the tree.
    fn remove_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&id).cloned() else {
            return;
        };
        self.release_pane(&pane, cx);
        if matches!(self.tree.close(id), Closed::Pane { .. }) {
            self.panes.remove(&id);
        }
    }

    /// `pane::Close`: the focused pane, or the window when it is the only one.
    /// Panes hidden by a view over all workspaces stay.
    pub(super) fn close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_split() {
            crate::menus::close_window(cx);
            return;
        }
        if self.aggregate.is_some() {
            return;
        }
        if self.switcher.is_some() {
            self.close_quick_switcher(window, cx);
        }
        self.remove_pane(self.tree.focused(), cx);
        self.enter_pane(false, window, cx);
        self.deselect_closed(cx);
        self.focus_shown(window, cx);
        cx.notify();
    }

    /// The focus fell on an empty pane and the selected conversation closed
    /// with its own: the sidebar highlights nothing.
    fn deselect_closed(&self, cx: &mut Context<Self>) {
        let pane = self.shown(cx);
        if pane.chat.is_some() || pane.collection.is_some() || pane.right.is_some() {
            return;
        }
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let closed = session
            .read(cx)
            .selected()
            .is_some_and(|c| self.pane_showing(c, cx).is_none());
        if closed {
            session.update(cx, |s, cx| s.deselect(cx));
        }
    }

    /// Back to one pane, the focused one: the workspace changes or goes.
    pub(super) fn collapse_panes(&mut self, cx: &mut Context<Self>) {
        if let Some(ready) = &self.ready {
            self.note_selection(ready.session.clone(), false, cx);
        }
        if !self.is_split() {
            return;
        }
        while self.is_split() {
            let Some(other) = self.tree.leaves().find(|id| *id != self.tree.focused()) else {
                break;
            };
            self.remove_pane(other, cx);
        }
        self.hold_panes(None, cx);
    }

    /// What a screen reader calls pane `id`: its place and what it shows.
    fn pane_label(&self, id: PaneId, index: usize, cx: &App) -> String {
        let pane = self.panes[&id].read(cx);
        let name = pane
            .chat
            .as_ref()
            .filter(|_| pane.collection.is_none())
            .and_then(|chat| {
                let state = self.ready.as_ref()?.session.read(cx).state();
                Some(
                    state
                        .conversations
                        .get(&chat.conversation)?
                        .name
                        .to_string(),
                )
            })
            .filter(|name| !name.is_empty());
        let name = name.unwrap_or_else(|| {
            if pane.collection.is_some() {
                t!(cx, "pane-screen").into_owned()
            } else if pane.chat.is_some() {
                t!(cx, "pane-conversation").into_owned()
            } else {
                t!(cx, "pane-empty").into_owned()
            }
        });
        t!(
            cx,
            "pane-label",
            index = index + 1,
            count = self.panes.len(),
            name = name
        )
        .into_owned()
    }

    /// The live region that says which pane took the focus.
    pub(super) fn pane_announcement(&self, cx: &App) -> Option<AnyElement> {
        if !self.is_split() {
            return None;
        }
        let focused = self.tree.focused();
        let index = self.tree.leaves().position(|id| id == focused)?;
        Some(
            div()
                .id("pane-announcement")
                .role(Role::Status)
                .aria_label(self.pane_label(focused, index, cx))
                .a11y_synthetic_children(components::a11y::polite_live_region)
                .absolute()
                .size(px(1.0))
                .overflow_hidden()
                .into_any_element(),
        )
    }

    /// The panes of a split window, laid out as the tree says. `offline` goes
    /// above the focused pane's composer.
    pub(super) fn pane_grid(
        &self,
        offline: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rects = self.pane_rects(window, cx);
        let mut offline = offline;
        let mut index = 0;
        self.grid_node(
            self.tree.root(),
            &rects,
            &mut index,
            &mut offline,
            window,
            cx,
        )
    }

    fn grid_node(
        &self,
        node: &Node,
        rects: &Rects,
        index: &mut usize,
        offline: &mut Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(id) => {
                let at = *index;
                *index += 1;
                let width = rects.get(id).map_or(0.0, |r| r.width);
                self.pane_cell(*id, at, px(width), offline, window, cx)
            }
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let border = cx.theme().colors().border;
                let first = self.grid_node(first, rects, index, offline, window, cx);
                let second = self.grid_node(second, rects, index, offline, window, cx);
                let row = matches!(axis, Axis::Row);
                let half = div()
                    .flex()
                    .flex_none()
                    .flex_basis(relative(*ratio))
                    .min_w_0()
                    .min_h_0()
                    .child(first);
                let divider = div().flex_none().bg(border);
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .map(|d| if row { d.flex_row() } else { d.flex_col() })
                    .child(half)
                    .child(if row {
                        divider.w(px(1.0)).h_full()
                    } else {
                        divider.h(px(1.0)).w_full()
                    })
                    .child(div().flex().flex_1().min_w_0().min_h_0().child(second))
                    .into_any_element()
            }
        }
    }

    fn pane_cell(
        &self,
        id: PaneId,
        index: usize,
        width: gpui::Pixels,
        offline: &mut Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = id == self.tree.focused();
        let colors = *cx.theme().colors();
        let label = self.pane_label(id, index, cx);
        let pane = self.panes[&id].read(cx);
        let focus = pane.focus.clone();
        let right: Option<AnyElement> = pane.right.as_ref().map(|p| match p {
            RightPanel::Profile(p) => p.panel.clone().into_any_element(),
            RightPanel::Group(p) => p.panel.clone().into_any_element(),
            RightPanel::Details(p) => p.panel.clone().into_any_element(),
            RightPanel::Thread(p) => p.panel.clone().into_any_element(),
            RightPanel::Plugin(p) => p.panel.clone().into_any_element(),
        });
        // Too narrow for both: the panel covers the conversation. A pane filled
        // with a thread alone is all panel.
        let thread_only = pane.chat.is_none()
            && matches!(pane.content, PaneContent::Empty { .. })
            && matches!(pane.right, Some(RightPanel::Thread(_)));
        let covers = thread_only || width < m::LAYOUT_CENTER_MIN + m::layout_detail_panel();
        let body_width = match (&right, covers) {
            (Some(_), false) => width - m::layout_detail_panel(),
            _ => width,
        };
        let body = (right.is_none() || !covers).then(|| {
            let col = div().flex().flex_col().flex_1().min_w_0().h_full();
            let offline = if focused { offline.take() } else { None };
            self.pane_body(col, id, body_width, offline, window, cx)
        });
        let panel = right.map(|p| {
            div()
                .h_full()
                .bg(colors.panel_background)
                .border_l_1()
                .border_color(colors.border)
                .map(|d| {
                    if covers {
                        d.flex_1().min_w_0()
                    } else {
                        d.flex_none().w(m::layout_detail_panel())
                    }
                })
                .child(div().size_full().child(p))
        });
        div()
            .id(("pane", id.number() as usize))
            .debug_selector(move || format!("pane-{index}"))
            .role(Role::Group)
            .aria_label(label)
            .track_focus(&focus)
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .border_1()
            .border_color(if focused {
                colors.border_focused
            } else {
                gpui::transparent_black()
            })
            .children(body)
            .children(panel)
            // A shape, not only a colour, says which pane has the focus.
            .children(focused.then(|| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(m::LAYOUT_SELECTION_RING)
                    .h(m::SPACE_9)
                    .bg(colors.border_focused)
            }))
            .into_any_element()
    }

    /// A pane nothing was opened in yet.
    pub(super) fn empty_pane(&self, id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let colors = *cx.theme().colors();
        let recent = match &self.panes[&id].read(cx).content {
            PaneContent::Empty { recent, .. } => recent.clone(),
            PaneContent::Filled => Vec::new(),
        };
        let mac = cfg!(target_os = "macos");
        let keys = components::keycap::key_caps(if mac { "cmd-k" } else { "ctrl-k" }, mac)
            .join(if mac { "" } else { "+" });
        let root = cx.entity().downgrade();
        div()
            .debug_selector(|| "empty-pane".into())
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(m::SPACE_3)
            .child(div().text_color(colors.text_muted).pb(m::SPACE_5).child(
                components::keycap::glyph_row(
                    &t!(cx, "pane-empty-hint", keys = keys).into_owned().into(),
                    m::ICON_SIZE_SM,
                    colors.text_muted,
                    cx,
                ),
            ))
            .children(recent.into_iter().enumerate().map(|(i, item)| {
                let root = root.clone();
                components::controls::on_activate_app(
                    components::controls::compact(components::controls::button(
                        ("pane-recent", i),
                        item.label.clone(),
                        components::controls::ButtonKind::Secondary,
                        true,
                        &colors,
                    )),
                    move |window, cx| {
                        root.update(cx, |this, cx| {
                            this.focus_split(id, window, cx);
                            this.pick(item.clone(), window, cx);
                        })
                        .ok();
                    },
                )
            }))
            .into_any_element()
    }

    /// F6's stops: the rail, the sidebar, then each pane in reading order.
    pub(super) fn focus_stops(&self, cx: &App) -> Vec<(PaneId, Pane)> {
        let focused = self.tree.focused();
        let mut stops = vec![(focused, Pane::Rail)];
        if self.ready.is_some() {
            stops.push((focused, Pane::Sidebar));
        }
        if self.aggregate.is_some() {
            stops.push((focused, Pane::Timeline));
            return stops;
        }
        for id in self.tree.leaves() {
            let pane = self.panes[&id].read(cx);
            if pane.collection.is_some() {
                stops.push((id, Pane::Timeline));
            } else if pane.chat.is_some() {
                stops.push((id, Pane::Timeline));
                stops.push((id, Pane::Composer));
            } else if self.is_split() {
                stops.push((id, Pane::Timeline));
            }
            if pane.right.is_some() {
                stops.push((id, Pane::RightPanel));
            }
        }
        stops
    }
}
