//! The split window (`docs/design/split-panes.md`): split, close, focus and
//! the grid of panes. With one pane nothing here runs while drawing.
//!
//! The focused pane follows the session's selected conversation; the others
//! keep theirs loaded for as long as they show it (`hold_panes`). Moving the
//! focus, splitting and closing read nothing: only the focused timeline says
//! what the user sees.

use components::header::PaneHeaderDrag;
use components::sidebar_handle::{HandleAction, PaneDivider, PaneDividerDrag, pane_divider};
use components::{SearchTarget, SwitchItem, SwitchTarget};
use domain::MessageId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, DragMoveEvent, Entity, Focusable as _,
    InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use themes::ActiveTheme as _;
use themes::metrics as m;

use super::{Pane, RightPanel, RootView, leave_composer, replace_collection};
use crate::actions::pane;
use crate::session::WorkspaceSession;
use crate::split::pane::{PaneContent, PaneView};
use crate::split::{
    Axis, Closed, Dir, Divider, DividerId, MAX_PANES, Node, PaneId, Rect, Rects, Size,
};

/// A pane header being dragged, until the button is up.
pub(super) struct PaneDrag {
    /// The number of the pane whose header it is.
    dragged: u32,
    /// The other pane under the pointer: a release there swaps the two.
    over: Option<PaneId>,
    /// Escape cancels, whatever holds the focus.
    _escape: Subscription,
}

/// The most conversations an empty pane lists.
const RECENT_ROWS: usize = 6;

/// A press on a pane divider, until the button is up.
pub(super) struct DividerPress {
    pub(super) id: DividerId,
    pub(super) axis: Axis,
    /// The window position of the press, along the divider's way.
    at: gpui::Pixels,
    /// How far past the line it was, known on the first move.
    grab: Option<f32>,
}

/// The least a pane is drawn.
fn pane_min() -> Size {
    Size {
        width: f32::from(m::LAYOUT_TIMELINE_MIN),
        height: f32::from(m::LAYOUT_SPLIT_MIN_HEIGHT),
    }
}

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
    fn resize(dir: Dir, cx: &mut App) {
        let handled = root(cx, move |this, window, cx| {
            this.resize_focused(dir, window, cx)
        });
        or_pass(handled, cx);
    }
    cx.on_action(|_: &pane::ResizeLeft, cx| resize(Dir::Left, cx));
    cx.on_action(|_: &pane::ResizeRight, cx| resize(Dir::Right, cx));
    cx.on_action(|_: &pane::ResizeUp, cx| resize(Dir::Up, cx));
    cx.on_action(|_: &pane::ResizeDown, cx| resize(Dir::Down, cx));
    cx.on_action(|_: &pane::Equalize, cx| {
        let handled = root(cx, |this, _, cx| this.equalize_panes(cx));
        or_pass(handled, cx);
    });
    // Any other window closes.
    cx.on_action(|_: &pane::Close, cx| {
        if !root(cx, |this, window, cx| {
            this.slide_closed(this.tree.focused(), window, cx, RootView::close_pane)
        }) {
            crate::menus::close_window(cx);
        }
    });
}

impl RootView {
    /// The window is split into two panes or more.
    pub(super) fn is_split(&self) -> bool {
        self.panes.len() > 1
    }

    /// The space the panes share: the window without the rail, the sidebar
    /// and the titlebar.
    pub(super) fn panes_area(&self, window: &Window, cx: &App) -> Rect {
        let viewport = window.viewport_size();
        let sidebar = self
            .sidebar_now(cx)
            .shown(viewport.width, self.sidebar_reserved(cx));
        Rect {
            x: 0.0,
            y: 0.0,
            width: f32::from(viewport.width - m::layout_rail() - sidebar),
            height: f32::from(if cfg!(target_os = "macos") {
                viewport.height - m::layout_titlebar()
            } else {
                viewport.height
            }),
        }
    }

    /// Where each pane is drawn: a zoomed one has the whole area. The others
    /// keep the place they come back to.
    pub(super) fn pane_rects(&self, window: &Window, cx: &App) -> Rects {
        let mut rects = self.arranged(window, cx).0;
        if let Some(id) = self.tree.zoomed() {
            rects.insert(id, self.panes_area(window, cx));
        }
        rects
    }

    fn arranged(&self, window: &Window, cx: &App) -> (Rects, Vec<Divider>) {
        self.tree.arrange(self.panes_area(window, cx), pane_min())
    }

    /// Moves divider `id` to the ratio `to` of what it is drawn with, within
    /// the minimums; nothing when they do not fit.
    fn move_divider(
        &mut self,
        id: DividerId,
        to: impl FnOnce(&Divider) -> f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let area = self.panes_area(window, cx);
        let dividers = self.tree.arrange(area, pane_min()).1;
        let Some(ratio) = dividers.iter().find(|d| d.id == id).map(to) else {
            return;
        };
        if self
            .tree
            .resize(id, ratio, area.size(), pane_min())
            .is_some()
        {
            self.slides.end();
            cx.notify();
        }
    }

    /// Puts divider `id` back in the middle, or as near as its panes allow.
    fn reset_divider(&mut self, id: DividerId, window: &Window, cx: &mut Context<Self>) {
        let area = self.panes_area(window, cx);
        if self.tree.reset(id, area.size(), pane_min()).is_some() {
            self.slides.end();
            cx.notify();
        }
    }

    /// Moves divider `id` by `steps` of [`m::SPACE_9`], right or down when
    /// positive.
    fn step_divider(&mut self, id: DividerId, steps: f32, window: &Window, cx: &mut Context<Self>) {
        let by = steps * f32::from(m::SPACE_9);
        self.move_divider(id, |d| d.ratio + by / d.length, window, cx);
    }

    /// `pane::Resize*`: the divider nearest the focused pane, one step.
    pub(super) fn resize_focused(&mut self, dir: Dir, window: &Window, cx: &mut Context<Self>) {
        // A zoomed pane shows no dividers: the ratios stay as they were.
        if self.aggregate.is_some() || self.tree.zoomed().is_some() {
            return;
        }
        let (axis, steps) = match dir {
            Dir::Left => (Axis::Row, -1.0),
            Dir::Right => (Axis::Row, 1.0),
            Dir::Up => (Axis::Column, -1.0),
            Dir::Down => (Axis::Column, 1.0),
        };
        if let Some(id) = self.tree.nearest_divider(self.tree.focused(), axis) {
            self.step_divider(id, steps, window, cx);
        }
    }

    /// `pane::Equalize`.
    pub(super) fn equalize_panes(&mut self, cx: &mut Context<Self>) {
        if self.aggregate.is_none() && self.is_split() && self.tree.zoomed().is_none() {
            self.tree.equalize();
            self.slides.end();
            cx.notify();
        }
    }

    /// `pane::ToggleZoom`.
    pub(super) fn toggle_zoom(
        &mut self,
        _: &pane::ToggleZoom,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.aggregate.is_none() && self.tree.toggle_zoom() {
            self.slides.end();
            cx.notify();
        }
    }

    /// A dragged pane header moved, seen by pane `id` before the pointer's
    /// own handlers: it is the target again only if `hover_pane` says so.
    fn drag_pane_over(
        &mut self,
        id: PaneId,
        ev: &DragMoveEvent<PaneHeaderDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.event.pressed_button != Some(gpui::MouseButton::Left) {
            // Released outside the window: no drop reaches us.
            self.pane_drag = None;
            cx.stop_active_drag(window);
            cx.notify();
            return;
        }
        if self.pane_drag.is_none() {
            let root = cx.entity().downgrade();
            let escape = cx.intercept_keystrokes(move |ev, window, cx| {
                if ev.keystroke.key != "escape" {
                    return;
                }
                let dragging = root.update(cx, |this, cx| {
                    cx.notify();
                    this.pane_drag.take().is_some()
                });
                if dragging.unwrap_or(false) && cx.stop_active_drag(window) {
                    cx.stop_propagation();
                }
            });
            self.pane_drag = Some(PaneDrag {
                dragged: ev.drag(cx).0,
                over: None,
                _escape: escape,
            });
        }
        if let Some(drag) = self.pane_drag.as_mut()
            && drag.over == Some(id)
        {
            drag.over = None;
            cx.notify();
        }
    }

    /// The pointer moved over pane `id` with nothing above it, which is where
    /// a release drops.
    fn hover_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
        if cx.has_active_drag()
            && let Some(drag) = self.pane_drag.as_mut()
            && drag.dragged != id.number()
        {
            drag.over = Some(id);
            cx.notify();
        }
    }

    /// The header of pane `dragged` was released over pane `id`.
    fn drop_pane(&mut self, id: PaneId, dragged: u32, cx: &mut Context<Self>) {
        let from = self.tree.leaves().find(|pane| pane.number() == dragged);
        if from.is_some_and(|from| self.tree.swap(from, id)) {
            self.slides.end();
            cx.notify();
        }
    }

    /// A key, double click or press on a pane divider.
    fn divider_action(
        &mut self,
        id: DividerId,
        axis: Axis,
        action: HandleAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            HandleAction::Grab(at) => {
                self.divider_press = Some(DividerPress {
                    id,
                    axis,
                    at,
                    grab: None,
                });
            }
            HandleAction::Reset => self.reset_divider(id, window, cx),
            HandleAction::Min => self.move_divider(id, |_| 0.0, window, cx),
            HandleAction::Max => self.move_divider(id, |_| 1.0, window, cx),
            HandleAction::Step(n) => self.step_divider(id, n as f32, window, cx),
        }
    }

    /// The pointer moved while divider `id`'s split sees a divider drag.
    fn drag_divider(
        &mut self,
        id: DividerId,
        ev: &DragMoveEvent<PaneDividerDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.drag(cx).0 != id.0 {
            return;
        }
        if ev.event.pressed_button != Some(gpui::MouseButton::Left) {
            // Released outside the window: no drop reaches us.
            self.finish_sidebar_drag(window, cx);
            return;
        }
        let dividers = self.arranged(window, cx).1;
        let Some(divider) = dividers.iter().find(|d| d.id == id) else {
            return;
        };
        let Some(press) = self.divider_press.as_mut().filter(|p| p.id == id) else {
            return;
        };
        let (start, length, to) = match press.axis {
            Axis::Row => (
                ev.bounds.origin.x,
                ev.bounds.size.width,
                ev.event.position.x,
            ),
            Axis::Column => (
                ev.bounds.origin.y,
                ev.bounds.size.height,
                ev.event.position.y,
            ),
        };
        let (start, length, to) = (f32::from(start), f32::from(length), f32::from(to));
        let grab = *press
            .grab
            .get_or_insert(f32::from(press.at) - (start + divider.ratio * length));
        if length > 0.0 {
            self.move_divider(id, |_| (to - grab - start) / length, window, cx);
        }
    }

    /// The other pane that shows conversation `c`.
    pub(super) fn pane_showing(
        &self,
        session: &Entity<WorkspaceSession>,
        c: &domain::ConversationId,
        cx: &App,
    ) -> Option<PaneId> {
        self.panes.iter().find_map(|(id, pane)| {
            let shown = pane.read(cx).chat.as_ref()?;
            (*id != self.tree.focused()
                && shown.conversation == *c
                && self.pane_session(*id, cx).as_ref() == Some(session))
            .then_some(*id)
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
        let room = self.has_room(axis, window, cx);
        if !room {
            let text = t!(cx, "pane-no-room").into_owned();
            self.notice(text, cx);
        }
        room
    }

    /// Whether the focused pane is large enough to split.
    pub(super) fn has_room(&self, axis: Axis, window: &Window, cx: &App) -> bool {
        // The size the pane has among the others, which splitting returns to.
        self.arranged(window, cx)
            .0
            .get(&self.tree.focused())
            .is_some_and(|r| match axis {
                Axis::Row => r.width / 2.0 >= f32::from(m::LAYOUT_TIMELINE_MIN),
                Axis::Column => r.height / 2.0 >= f32::from(m::LAYOUT_SPLIT_MIN_HEIGHT),
            })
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
        // The panel moves into its pane, where nothing slides.
        self.release_leaving(cx);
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
        self.slide_open(id, axis, window, cx);
        self.hold_panes(None, window, cx);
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
        let shown_here = self.ready.as_ref().map(|r| r.session.clone());
        !self.panes.keys().any(|id| {
            self.pane_session(*id, cx) == shown_here
                && (self.panes[id].read(cx).chat.as_ref())
                    .is_some_and(|c| c.conversation == conversation)
        })
    }

    /// A thread opened in an empty pane whose conversation another pane shows
    /// stays here on its own: one conversation is never on screen twice.
    pub(super) fn keep_thread_here(&mut self, c: &domain::ConversationId, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        if self.pane_showing(&session, c, cx).is_none() {
            return;
        }
        let Some(opens) = self.session().map(|s| s.read(cx).opens()) else {
            return;
        };
        self.in_pane(cx, |p, _| p.content.wait_from(opens));
    }

    /// The pane, focused or not, whose right column holds the thread `root` of
    /// `session` (ids repeat across workspaces).
    pub(super) fn pane_with_thread(
        &self,
        session: &Entity<WorkspaceSession>,
        root: &MessageId,
        cx: &App,
    ) -> Option<PaneId> {
        self.panes.iter().find_map(|(id, pane)| {
            let Some(RightPanel::Thread(t)) = &pane.read(cx).right else {
                return None;
            };
            (t.panel.read(cx).root() == root
                && self.pane_session(*id, cx).as_ref() == Some(session))
            .then_some(*id)
        })
    }

    /// The pane, focused or not, that shows conversation `c` of `session`.
    pub(super) fn pane_with_conversation(
        &self,
        session: &Entity<WorkspaceSession>,
        c: &domain::ConversationId,
        cx: &App,
    ) -> Option<PaneId> {
        self.panes.iter().find_map(|(id, pane)| {
            let chat = pane.read(cx).chat.as_ref()?;
            (chat.conversation == *c && self.pane_session(*id, cx).as_ref() == Some(session))
                .then_some(*id)
        })
    }

    /// A thread asked for from a timeline of `session` opens in that
    /// timeline's pane.
    pub(super) fn open_thread_from_timeline(
        &mut self,
        session: &Entity<WorkspaceSession>,
        root: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.pane_with_conversation(session, &root.conversation, cx) {
            self.focus_split(id, window, cx);
        }
        self.open_thread_panel(root, window, cx);
    }

    /// "Open thread in split": a thread pane right of the one it was asked
    /// from, in the same workspace. A thread pane that has it is focused; a
    /// panel that shows it moves.
    pub(super) fn open_thread_in_split(
        &mut self,
        session: &Entity<WorkspaceSession>,
        root: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let holder = self.pane_with_thread(session, &root, cx);
        if let Some(id) = holder
            && matches!(self.panes[&id].read(cx).content, PaneContent::Thread { .. })
        {
            self.focus_split(id, window, cx);
            self.focus_shown(window, cx);
            return;
        }
        if let Some(id) = self.pane_with_conversation(session, &root.conversation, cx) {
            self.focus_split(id, window, cx);
        }
        if !self.can_split(Axis::Row, window, cx) {
            return;
        }
        // Held over the move, so its replies are not loaded again.
        session.update(cx, |s, cx| s.open_thread(root.clone(), cx));
        if let Some(pane) = holder.and_then(|id| self.panes.get(&id).cloned()) {
            pane.update(cx, |p, cx| {
                p.close_right(cx);
                p.release_leaving(cx);
                cx.notify();
            });
        }
        self.add_pane(Axis::Row, window, cx);
        self.open_thread_panel(root.clone(), window, cx);
        session.update(cx, |s, cx| s.close_thread(root, cx));
    }

    /// "Open in Split": `c` in a new pane right of the focused one, or the
    /// pane that already shows it.
    pub(super) fn open_in_split(
        &mut self,
        c: domain::ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.split_for(&c, window, cx) == Some(true)
            && let Some(session) = self.ready.as_ref().map(|r| r.session.clone())
        {
            session.update(cx, |s, cx| s.open(c, cx));
        }
    }

    /// A search hit in a pane of its own, as "Open in Split": a message hit is
    /// jumped to, also in a pane that shows its conversation already.
    pub(super) fn open_hit_in_split(
        &mut self,
        target: &SearchTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            SearchTarget::Message(id) => {
                if self.split_for(&id.conversation, window, cx).is_some() {
                    self.open_hit(id.clone(), cx);
                }
            }
            SearchTarget::Conversation(c) => {
                if self.split_for(c, window, cx) == Some(true) {
                    self.open_result(c.clone(), cx);
                }
            }
            SearchTarget::Person(_) => {}
        }
    }

    /// The pane for conversation `c`, focused: the one that shows it
    /// (`false`), or a new one right of the focused pane, still to be opened
    /// (`true`). `None` when no pane fits.
    fn split_for(
        &mut self,
        c: &domain::ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let session = self.ready.as_ref()?.session.clone();
        // An all-workspaces view would hide what this changes.
        self.close_aggregate(window, cx);
        if let Some(id) = self.pane_with_conversation(&session, c, cx) {
            self.focus_split(id, window, cx);
            // A screen, the pins or a panel over the conversation give way.
            self.set_collection(None, cx);
            self.in_pane(cx, |p, _| p.pins = None);
            self.uncover(window, cx);
            self.focus_shown(window, cx);
            return Some(false);
        }
        if !self.can_split(Axis::Row, window, cx) {
            return None;
        }
        self.add_pane(Axis::Row, window, cx);
        Some(true)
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
    pub(super) fn watch_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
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
        self.move_focus(id, true, window, cx);
        self.set_collection(None, cx);
        self.in_pane(cx, |p, _| p.pins = None);
        self.uncover(window, cx);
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
    pub(super) fn follow_focused_pane(&self, cx: &mut Context<Self>) {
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
        self.in_pane(cx, |p, _| p.content = PaneContent::empty(opens));
        self.follow_focused_pane(cx);
        self.focus_shown(window, cx);
    }

    /// Conversations left, archived or deleted: the panes without the focus
    /// that show one become empty, as the focused one moves on.
    pub(super) fn conversations_closed(
        &mut self,
        session: &Entity<WorkspaceSession>,
        gone: &[domain::ConversationId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_split() {
            return;
        }
        // The session opened the next one: the focused pane takes it first.
        self.sync_chat(window, cx);
        for c in gone {
            let Some(pane) = self
                .pane_showing(session, c, cx)
                .and_then(|id| self.panes.get(&id).cloned())
            else {
                continue;
            };
            self.release_pane(&pane, cx);
            let opens = session.read(cx).opens();
            pane.update(cx, |p, cx| {
                p.chat = None;
                p.pins = None;
                p.content = PaneContent::empty(opens);
                cx.notify();
            });
        }
        // A thread of a gone conversation goes too, wherever it is.
        let threads: Vec<_> = (self.panes.iter())
            .filter(|(id, p)| {
                matches!(&p.read(cx).content,
                    PaneContent::Thread { root, .. } if gone.contains(&root.conversation))
                    && self.pane_session(**id, cx).as_ref() == Some(session)
            })
            .map(|(_, p)| p.clone())
            .collect();
        for pane in threads {
            pane.update(cx, |p, cx| {
                p.close_right(cx);
                p.release_leaving(cx);
                cx.notify();
            });
        }
        self.hold_panes(None, window, cx);
        self.follow_focused_pane(cx);
        cx.notify();
    }

    /// Tells the session what the panes without the focus show, which stays
    /// loaded until the next call, and which conversation the focus went to.
    pub(super) fn hold_panes(
        &mut self,
        entered: Option<domain::ConversationId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.ready.as_ref().map(|r| r.session.clone());
        // Each session holds what its own panes show.
        for session in self.pane_sessions(cx) {
            let beside = self
                .panes
                .iter()
                .filter(|(id, _)| **id != self.tree.focused())
                .filter(|(id, _)| self.pane_session(**id, cx).as_ref() == Some(&session))
                .filter_map(|(_, p)| Some(p.read(cx).chat.as_ref()?.conversation.clone()))
                .collect();
            let entered = entered
                .clone()
                .filter(|_| focused.as_ref() == Some(&session));
            session.update(cx, |s, cx| s.show_in_panes(entered, beside, cx));
        }
        self.publish_panes(window, cx);
    }

    /// The focused pane changed: its conversation becomes the selected one and
    /// the other panes' stay loaded. Neither reads anything: the timeline
    /// reports what is seen once it has the focus.
    pub(super) fn enter_pane(&mut self, opened: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_pane_session(window, cx);
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            // Its workspace has no session: the other panes keep theirs.
            self.hold_panes(None, window, cx);
            cx.notify();
            return;
        };
        let entered = self
            .shown(cx)
            .chat
            .as_ref()
            .map(|c| (c.conversation.clone(), c.timeline.clone()));
        let (conversation, timeline) = entered.unzip();
        self.hold_panes(conversation.filter(|_| !opened), window, cx);
        if let Some(timeline) = timeline {
            timeline.update(cx, |t, cx| t.set_pane_focused(true, cx));
        }
        // A thread restored here without the focus is looked at now.
        if let Some(panel) = self.thread_panel(cx) {
            let root = panel.read(cx).root().clone();
            session.update(cx, |s, cx| s.apply(domain::Input::ThreadShown(root), cx));
        }
        let opens = session.read(cx).opens();
        self.in_pane(cx, |p, _| {
            p.content.wait_from(opens);
            p.opens_seen = opens;
        });
        self.await_next_opened(cx);
        self.follow_focused_pane(cx);
        let unfilled = self.shown(cx).is_unfilled();
        self.sync_chat(window, cx);
        if unfilled {
            self.follow_focused_pane(cx);
        }
        cx.notify();
    }

    /// Moves the keyboard into the focused pane: the panel that covers it, its
    /// screen, composer or, with none of them, the pane itself.
    pub(super) fn focus_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.covered(self.tree.focused(), window, cx)
            && let Some(focus) = self.right_panel_focus(cx)
        {
            window.focus(&focus, cx);
            return;
        }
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
        // A zoomed pane covers the others: they are where the tree has them.
        let rects = self.arranged(window, cx).0;
        let Some(id) = self.tree.neighbour(self.tree.focused(), dir, &rects) else {
            return;
        };
        self.focus_split(id, window, cx);
        self.focus_shown(window, cx);
    }

    /// Empties a pane that is about to go: drafts are kept, panels closed.
    pub(super) fn release_pane(&mut self, pane: &Entity<PaneView>, cx: &mut Context<Self>) {
        let shown = pane.read(cx);
        let own = shown.session.clone();
        let window = self.ready.as_ref().filter(|_| shown.waiting.is_none());
        let Some(session) = own.or_else(|| window.map(|r| r.session.clone())) else {
            return;
        };
        let sidebar = self.sidebar_of(&session, cx);
        if let Some(chat) = &pane.read(cx).chat {
            let key = domain::DraftKey {
                conversation: chat.conversation.clone(),
                thread: None,
            };
            let composer = chat.composer.clone();
            leave_composer(&session, &composer, key, cx);
        }
        pane.update(cx, |p, cx| {
            p.close_right(cx);
            p.release_leaving(cx);
            replace_collection(&mut p.collection, &session, &sidebar, None, cx);
        });
    }

    /// Pane `id` stays, for `ws`, whose session ended.
    pub(super) fn empty_pane_for(
        &mut self,
        id: PaneId,
        ws: settings::WorkspaceKey,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.panes.get(&id).cloned() {
            self.release_pane(&pane, cx);
            pane.update(cx, |p, _| p.wait_for(ws));
        }
    }

    /// Drops pane `id` from the tree.
    pub(super) fn remove_pane(&mut self, id: PaneId, cx: &mut Context<Self>) {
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
        let joins = self.popout_joins(self.tree.focused(), cx);
        self.remove_pane(self.tree.focused(), cx);
        super::split_popout::join_popouts(joins, cx);
        self.enter_pane(false, window, cx);
        self.deselect_closed(cx);
        self.focus_shown(window, cx);
        cx.notify();
    }

    /// Removes pane `id` if nothing filled it, also under a view over all
    /// workspaces. The keyboard moves only if it was in that pane, so an open
    /// switcher keeps it and its text.
    pub(super) fn discard_empty_pane(
        &mut self,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.panes.get(&id).map(|p| p.read(cx)) else {
            return;
        };
        if !pane.is_empty() || !self.is_split() {
            return;
        }
        let had_keyboard = pane.focus.contains_focused(window, cx);
        let was_focused = id == self.tree.focused();
        self.remove_pane(id, cx);
        if was_focused {
            self.enter_pane(false, window, cx);
            self.deselect_closed(cx);
        } else {
            self.hold_panes(None, window, cx);
        }
        if had_keyboard {
            self.focus_shown(window, cx);
        }
        cx.notify();
    }

    /// The focus fell on an empty pane and the selected conversation closed
    /// with its own: the sidebar highlights nothing.
    pub(super) fn deselect_closed(&self, cx: &mut Context<Self>) {
        if !self.shown(cx).is_empty() {
            return;
        }
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let closed = session
            .read(cx)
            .selected()
            .is_some_and(|c| self.pane_showing(&session, c, cx).is_none());
        if closed {
            session.update(cx, |s, cx| s.deselect(cx));
        }
    }

    /// Back to one pane, the focused one: the workspace changes or goes.
    pub(super) fn collapse_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ready) = &self.ready {
            self.note_selection(ready.session.clone(), false, cx);
        }
        self.slides.end();
        if !self.is_split() {
            return;
        }
        while self.is_split() {
            let Some(other) = self.tree.leaves().find(|id| *id != self.tree.focused()) else {
                break;
            };
            self.remove_pane(other, cx);
        }
        self.hold_panes(None, window, cx);
    }

    /// Pictures in a pane load through its workspace, also in what the pane
    /// left open over the window when the focus moved to another workspace's.
    fn in_workspace_of(&self, id: PaneId, body: AnyElement, cx: &App) -> AnyElement {
        match self.pane_session(id, cx).filter(|_| self.is_split()) {
            Some(s) => {
                let ws = s.read(cx).state().workspace.clone();
                ::media::scoped(ws, body).into_any_element()
            }
            None => body,
        }
    }

    /// What a screen reader calls pane `id`: its place and what it shows.
    fn pane_label(&self, id: PaneId, index: usize, cx: &App) -> String {
        let pane = self.panes[&id].read(cx);
        let name_of = |c: &domain::ConversationId| {
            let session = self.pane_session(id, cx)?;
            let state = session.read(cx).state();
            Some(state.conversations.get(c)?.name.to_string()).filter(|name| !name.is_empty())
        };
        let conversation = || t!(cx, "pane-conversation").into_owned();
        let name = if let Some(c) = &pane.collection {
            match c.kind.sidebar_view() {
                Some(view) => view.label(&i18n::gpui::localizer(cx)).to_string(),
                None => t!(cx, "pane-screen").into_owned(),
            }
        } else if let Some(chat) = &pane.chat {
            name_of(&chat.conversation).unwrap_or_else(conversation)
        } else if let PaneContent::Thread { root, .. } = &pane.content {
            let name = name_of(&root.conversation).unwrap_or_else(conversation);
            t!(cx, "pane-thread", name = name).into_owned()
        } else if let Some(name) =
            (pane.waiting.as_ref()).and_then(|ws| self.workspaces.read(cx).display_name(ws, cx))
        {
            name.to_string()
        } else {
            t!(cx, "pane-empty").into_owned()
        };
        let shows = pane.collection.is_some()
            || pane.chat.is_some()
            || matches!(pane.content, PaneContent::Thread { .. });
        let name = match self.pane_workspace_name(id, cx).filter(|_| shows) {
            Some(ws) => t!(
                cx,
                "pane-name-workspace",
                name = name,
                workspace = ws.to_string()
            )
            .into_owned(),
            None => name,
        };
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
        let mut offline = offline;
        // The others are not drawn, so they ask for no frames.
        if let Some(id) = self.tree.zoomed() {
            let index = self.tree.leaves().position(|p| p == id).unwrap_or(0);
            let width = px(self.panes_area(window, cx).width);
            let cell = self.pane_cell(id, index, width, &mut offline, window, cx);
            return div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(cell)
                .into_any_element();
        }
        let (rects, dividers) = self.arranged(window, cx);
        let mut arranged = (rects, dividers.into_iter());
        let mut index = 0;
        self.grid_node(
            self.tree.root(),
            &mut arranged,
            &mut index,
            &mut offline,
            window,
            cx,
        )
    }

    fn grid_node(
        &self,
        node: &Node,
        arranged: &mut (Rects, std::vec::IntoIter<Divider>),
        index: &mut usize,
        offline: &mut Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(id) => {
                let at = *index;
                *index += 1;
                let width = arranged.0.get(id).map_or(0.0, |r| r.width);
                self.pane_cell(*id, at, px(width), offline, window, cx)
            }
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let border = cx.theme().colors().border;
                // Pre-order, as the tree numbers them.
                let drawn = arranged.1.next();
                let first = self.grid_node(first, arranged, index, offline, window, cx);
                let second = self.grid_node(second, arranged, index, offline, window, cx);
                let row = matches!(axis, Axis::Row);
                let ratio = drawn.map_or(*ratio, |d| d.ratio);
                let handle = drawn.map(|d| self.divider_handle(d, cx));
                let half = div()
                    .flex()
                    .flex_none()
                    .flex_basis(relative(ratio))
                    .min_w_0()
                    .min_h_0()
                    .child(first);
                let divider = div().flex_none().bg(border);
                let id = drawn.map_or(DividerId(0), |d| d.id);
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .map(|d| if row { d.flex_row() } else { d.flex_col() })
                    .on_drag_move(cx.listener(
                        move |this, ev: &DragMoveEvent<PaneDividerDrag>, window, cx| {
                            this.drag_divider(id, ev, window, cx)
                        },
                    ))
                    .child(half)
                    .child(if row {
                        divider.w(m::border_width_hairline()).h_full()
                    } else {
                        divider.h(m::border_width_hairline()).w_full()
                    })
                    .child(div().flex().flex_1().min_w_0().min_h_0().child(second))
                    // After the panes, so none paints over it.
                    .children(handle)
                    // The outermost split is as large as the panes' area.
                    .when(id == DividerId(0), |d| {
                        d.child(self.measure_panes())
                            .children(self.pane_grounds(window, cx))
                    })
                    .into_any_element()
            }
        }
    }

    /// The handle over one split's line.
    fn divider_handle(&self, d: Divider, cx: &mut Context<Self>) -> AnyElement {
        let root = cx.entity();
        let (id, axis) = (d.id, d.axis);
        let state = PaneDivider {
            index: id.0,
            axis: match axis {
                Axis::Row => gpui::Axis::Horizontal,
                Axis::Column => gpui::Axis::Vertical,
            },
            share: d.ratio,
            range: d.range,
            dragging: self.divider_press.as_ref().is_some_and(|p| p.id == id),
        };
        let label = t!(cx, "pane-divider-label").into_owned().into();
        pane_divider(&state, label, cx, move |action, window, cx| {
            root.update(cx, |this, cx| {
                this.divider_action(id, axis, action, window, cx)
            })
        })
        .into_any_element()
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
        // Fades as the focus moves; 0 without it, 1 with it.
        let ring = components::motion::toggle(("pane-focus", id.number()), focused, window, cx);
        let colors = *cx.theme().colors();
        let focus_color = colors.border_focused.opacity(ring);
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
        let covers = panel_covers(pane, width);
        let body_width = match (&right, covers) {
            (Some(_), false) => width - m::layout_detail_panel(),
            _ => width,
        };
        let body = (right.is_none() || !covers).then(|| {
            let col = div().flex().flex_col().flex_1().min_w_0().h_full();
            let offline = if focused { offline.take() } else { None };
            let body = self.pane_body(col, id, body_width, offline, window, cx);
            self.in_workspace_of(id, body, cx)
        });
        let panel = right.map(|p| {
            div()
                .h_full()
                .bg(colors.panel_background)
                .border_l(m::border_width_hairline())
                .border_color(colors.border)
                .map(|d| {
                    if covers {
                        d.flex_1().min_w_0()
                    } else {
                        d.flex_none().w(m::layout_detail_panel())
                    }
                })
                .child(
                    div()
                        .size_full()
                        .child(self.in_workspace_of(id, p.into_any_element(), cx)),
                )
        });
        let drop_target = self.pane_drag.as_ref().and_then(|d| d.over) == Some(id);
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
            .border(m::border_width_hairline())
            .border_color(focus_color)
            .children(body)
            .children(panel)
            // A shape, not only a colour, says which pane has the focus.
            .children((ring > 0.0).then(|| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(m::LAYOUT_SELECTION_RING)
                    .h(m::SPACE_9)
                    .bg(focus_color)
            }))
            .on_drag_move(cx.listener(
                move |this, ev: &DragMoveEvent<PaneHeaderDrag>, window, cx| {
                    this.drag_pane_over(id, ev, window, cx)
                },
            ))
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.hover_pane(id, cx)))
            .on_drop(
                cx.listener(move |this, drag: &PaneHeaderDrag, _, cx| {
                    this.drop_pane(id, drag.0, cx)
                }),
            )
            .children((drop_target && cx.has_active_drag()).then(|| {
                components::header::pane_drop_ring(colors.border_focused)
                    .debug_selector(|| "pane-drop-target".into())
            }))
            .into_any_element()
    }

    /// A pane nothing was opened in yet.
    pub(super) fn empty_pane(&self, id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let colors = *cx.theme().colors();
        let recent = match &self.panes[&id].read(cx).content {
            PaneContent::Empty { recent, .. } => recent.clone(),
            _ => Vec::new(),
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
    pub(super) fn focus_stops(&self, window: &Window, cx: &App) -> Vec<(PaneId, Pane)> {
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
            // What a panel covers is not drawn, so it is no stop.
            if self.covered(id, window, cx) {
            } else if pane.collection.is_some() {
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

    /// Whether the right panel of pane `id` is drawn over all of it. Never in
    /// a window that is not split: its panel leaves room for the conversation.
    pub(super) fn covered(&self, id: PaneId, window: &Window, cx: &App) -> bool {
        self.panes[&id].read(cx).right.is_some() && self.panel_would_cover(id, window, cx)
    }

    /// Whether a right panel of pane `id` is or would be drawn over all of it.
    pub(super) fn panel_would_cover(&self, id: PaneId, window: &Window, cx: &App) -> bool {
        self.is_split()
            && self
                .pane_rects(window, cx)
                .get(&id)
                .is_some_and(|r| panel_covers(self.panes[&id].read(cx), px(r.width)))
    }

    /// Closes the panel that covers the focused pane, whose conversation was
    /// opened. Returns whether there was one.
    pub(super) fn uncover(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let covered = self.covered(self.tree.focused(), window, cx);
        if covered {
            self.close_right(cx);
            cx.notify();
        }
        covered
    }

    /// The focused pane takes what its session opened: a conversation opened
    /// since it last did comes out from under a panel.
    pub(super) fn uncover_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let opens = session.read(cx).opens();
        let seen = self.in_pane(cx, |p, _| std::mem::replace(&mut p.opens_seen, opens));
        let shows = self.shown_conversation(cx).is_some()
            && self.shown_conversation(cx) == session.read(cx).selected();
        if seen != opens && shows && self.uncover(window, cx) {
            self.focus_shown(window, cx);
        }
    }

    /// The focused pane opens a panel for what was opened until now: that does
    /// not uncover it ([`Self::uncover_opened`]).
    pub(super) fn note_panel_opened(&self, cx: &mut Context<Self>) {
        if let Some(opens) = self.session().map(|s| s.read(cx).opens()) {
            self.in_pane(cx, |p, _| p.opens_seen = opens);
        }
    }

    /// Makes room for Threads, Later or a catch-up in the focused pane: they
    /// keep an open thread beside them, unless it would cover them.
    pub(super) fn close_right_for_view(&self, window: &Window, cx: &mut Context<Self>) {
        let thread = matches!(self.shown(cx).right, Some(RightPanel::Thread(_)));
        if !thread || (self.is_split() && too_narrow_for_panel(self.pane_width(window, cx))) {
            self.close_right(cx);
        }
    }

    /// Tells each pane's timeline whether it is on screen, so that nothing is
    /// marked read under a panel, a screen, another tab or a view over all
    /// workspaces. Under a panel the selected conversation notifies too, and
    /// the keyboard leaves it for the panel.
    pub(super) fn sync_covered(&self, window: &Window, cx: &mut Context<Self>) {
        let focused = self.tree.focused();
        let selected_covered =
            self.thread_coming == Some(focused) || self.covered(focused, window, cx);
        // A thread that fills the focused pane, over a conversation or alone.
        let thread_on_screen = match &self.panes[&focused].read(cx).right {
            Some(RightPanel::Thread(t))
                if self.aggregate.is_none() && self.covered(focused, window, cx) =>
            {
                Some(t.panel.read_untracked(cx).root().clone())
            }
            _ => None,
        };
        if let Some(session) = self.session().cloned() {
            session.update(cx, |s, _| {
                s.set_selected_covered(selected_covered);
                s.set_thread_on_screen(thread_on_screen);
            });
        }
        if self.aggregate.is_none()
            && self.covered(focused, window, cx)
            && let Some(chat) = &self.panes[&focused].read(cx).chat
            && (chat.composer.focus_handle(cx).contains_focused(window, cx)
                || chat.timeline.focus_handle(cx).contains_focused(window, cx))
        {
            cx.defer_in(window, |this, window, cx| this.focus_shown(window, cx));
        }
        for (id, pane) in &self.panes {
            let covered = self.aggregate.is_some()
                || self.tree.zoomed().is_some_and(|zoomed| zoomed != *id)
                || self.thread_coming == Some(*id)
                || self.covered(*id, window, cx);
            let pane = pane.read(cx);
            let Some(chat) = &pane.chat else {
                continue;
            };
            let covered = covered
                || pane.collection.is_some()
                || chat.files.is_some()
                || chat.canvas_view.is_some();
            let timeline = chat.timeline.clone();
            // Untracked: the root does not repaint for its timelines.
            if timeline.read_untracked(cx).is_covered() != covered {
                timeline.update(cx, |t, cx| t.set_covered(covered, cx));
            }
        }
    }
}

/// Whether the right panel of `pane`, `width` wide, has all of it: too narrow
/// for both, or a thread alone.
fn panel_covers(pane: &PaneView, width: gpui::Pixels) -> bool {
    matches!(pane.content, PaneContent::Thread { .. }) || too_narrow_for_panel(width)
}

/// Whether a split pane `width` wide has no room for a panel beside its
/// conversation or screen.
fn too_narrow_for_panel(width: gpui::Pixels) -> bool {
    width < m::LAYOUT_CENTER_MIN + m::layout_detail_panel()
}
