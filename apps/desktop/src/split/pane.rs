//! What one split pane shows: a conversation or a centre view, its pins and
//! its right panel.

use components::{
    BookmarksBar, ChannelDetailsPanel, Composer, PinsPopover, ProfilePanel, RemindersView,
    SavedView, ScheduledView, SearchPanel, Sidebar, SwitchItem, ThreadPanel, ThreadsView, Timeline,
};
use std::sync::Arc;

use domain::{ConversationId, MessageId};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, IntoElement as _, Subscription,
};

use settings::WorkspaceKey;

use crate::nav_history::NavHistory;
use crate::root_view::thread_key;
use crate::session::WorkspaceSession;

/// Where a pane's conversation comes from.
pub(crate) enum PaneContent {
    /// The session's selected conversation while the pane has the focus, and
    /// whatever screen was opened over it.
    Filled,
    /// Split off and no conversation yet: it takes the next one opened after
    /// `opens` (the session's open counter). A screen can fill it meanwhile.
    Empty {
        opens: u64,
        /// What the switcher offered first, to pick with a click.
        recent: Vec<SwitchItem>,
    },
    /// A thread alone (the right panel holds it). A conversation opened
    /// after `opens` takes the pane.
    Thread { opens: u64, root: MessageId },
    /// A screen alone (`PaneView::collection`), with no conversation under it.
    Screen { opens: u64 },
}

impl PaneContent {
    /// Nothing but the next open conversation fills the pane.
    pub(crate) fn empty(opens: u64) -> Self {
        Self::Empty {
            opens,
            recent: Vec::new(),
        }
    }

    /// The open counter of a pane with no conversation: it takes the next one
    /// opened after it.
    pub(crate) fn waiting(&self) -> Option<u64> {
        match self {
            Self::Filled => None,
            Self::Empty { opens, .. } | Self::Thread { opens, .. } | Self::Screen { opens } => {
                Some(*opens)
            }
        }
    }

    /// Lets the pane wait for an open after `now`.
    pub(crate) fn wait_from(&mut self, now: u64) {
        match self {
            Self::Filled => {}
            Self::Empty { opens, .. } | Self::Thread { opens, .. } | Self::Screen { opens } => {
                *opens = now;
            }
        }
    }
}

/// One pane of the window. `RootView` draws it and wires its events; the pane
/// holds what is shown and the focus handle that contains all of it.
pub(crate) struct PaneView {
    pub(crate) content: PaneContent,
    /// Follows the keyboard into the pane, however it got there (a click,
    /// Tab); set once the window is split.
    pub(crate) focus_in: Option<Subscription>,
    pub(crate) session: Option<Entity<WorkspaceSession>>,
    /// The workspace of a pane without a session (it could not start, is
    /// signed out or still starting): the pane fills when one arrives.
    pub(crate) waiting: Option<WorkspaceKey>,
    pub(crate) chat: Option<Chat>,
    /// The one open right-column panel (search, profile, details, thread or
    /// plugin): opening another replaces it.
    pub(crate) right: Option<RightPanel>,
    /// Threads and member lists the session still holds for a panel that is
    /// sliding out; released when the slide ends or the panel is replaced.
    pub(crate) leaving: Vec<Leaving>,
    /// A workspace view (Threads, Later, Scheduled, Reminders, Drafts, People
    /// or a catch-up) filling the centre column. Written only through
    /// `RootView::set_collection`.
    pub(crate) collection: Option<CollectionPane>,
    /// The pins popover under the header.
    pub(crate) pins: Option<PinsPane>,
    pub(crate) focus: FocusHandle,
    /// The session's open counter when the pane last took what was opened, or
    /// opened a panel: a conversation opened after it uncovers the pane.
    pub(crate) opens_seen: u64,
    /// Back and forward in this pane; `clear` keeps it.
    pub(crate) history: NavHistory,
    /// What the pane showed before the restart, until it is back; `clear`
    /// keeps it.
    pub(crate) restore: Option<crate::split::saved::SavedPane>,
}

impl PaneView {
    /// Nothing on screen: no conversation, screen or panel.
    pub(crate) fn is_empty(&self) -> bool {
        self.chat.is_none() && self.collection.is_none() && self.right.is_none()
    }

    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            content: PaneContent::Filled,
            focus_in: None,
            session: None,
            waiting: None,
            chat: None,
            right: None,
            leaving: Vec::new(),
            collection: None,
            pins: None,
            focus: cx.focus_handle(),
            opens_seen: 0,
            history: NavHistory::new(),
            restore: None,
        }
    }

    /// Nothing shown and no workspace.
    pub(crate) fn clear(&mut self) {
        self.content = PaneContent::Filled;
        self.session = None;
        self.waiting = None;
        self.chat = None;
        self.right = None;
        self.leaving.clear();
        self.collection = None;
        self.pins = None;
    }

    /// Starts empty on `session`.
    pub(crate) fn show_session(&mut self, session: Entity<WorkspaceSession>) {
        self.clear();
        self.session = Some(session);
    }

    /// Shows workspace `ws`, which has no session.
    pub(crate) fn wait_for(&mut self, ws: WorkspaceKey) {
        self.clear();
        self.waiting = Some(ws);
    }

    /// It takes the conversation its session has open, and shows nothing yet.
    pub(crate) fn is_unfilled(&self) -> bool {
        matches!(self.content, PaneContent::Filled) && self.is_empty()
    }

    /// The conversation's tab: Files, Canvas or, with neither, Messages.
    pub(crate) fn set_tab(
        &mut self,
        files: Option<(Entity<components::FilesTab<WorkspaceSession>>, Subscription)>,
        canvas: Option<Entity<components::CanvasView<WorkspaceSession>>>,
    ) {
        if let Some(chat) = &mut self.chat {
            (chat.files, chat.files_sub) = files.unzip();
            chat.canvas_view = canvas;
        }
    }

    /// Empties the right column. A thread there keeps its composer text as a
    /// draft. The session lets go of a thread or a member list once the panel
    /// has slid out (see [`PaneView::release_leaving`]), or at once when
    /// motion holds still.
    pub(crate) fn close_right(&mut self, cx: &mut App) {
        let Some(session) = &self.session else {
            return;
        };
        match self.right.take() {
            Some(RightPanel::Thread(t)) => {
                let panel = t.panel.read(cx);
                let root = panel.root().clone();
                let composer = panel.composer().clone();
                crate::root_view::leave_composer(session, &composer, thread_key(&root), cx);
                self.leaving.push(Leaving::Thread(root));
                if let PaneContent::Thread { opens, .. } = self.content {
                    self.content = PaneContent::empty(opens);
                }
            }
            // The member list on the session goes with the panel.
            Some(RightPanel::Group(p)) => {
                let id = p.panel.read(cx).group_id().clone();
                self.leaving.push(Leaving::Group(id));
            }
            // A plugin's panel replaced by another view is closed the way
            // the user closing it is: the plugin hears `Closed`, and the
            // panel leaves the plugin UI (its page's web view and WebKit
            // processes with it), so nothing hidden is left behind.
            Some(RightPanel::Plugin(p)) => {
                let id = p.panel.read(cx).view_id().clone();
                session.update(cx, |s, cx| {
                    s.plugin_view_event(&id, client_plugin_view::ViewEvent::Closed, cx)
                });
                if let Some(handle) = cx
                    .try_global::<crate::plugins::ui::PluginUiHandle>()
                    .cloned()
                {
                    handle.0.update(cx, |u, cx| u.close(&id, cx));
                }
            }
            _ => {}
        }
        if components::motion::still(cx) {
            self.release_leaving(cx);
        }
    }

    /// Lets go of what closed panels held on the session. A member list a
    /// group panel on screen now uses stays.
    pub(crate) fn release_leaving(&mut self, cx: &mut App) {
        let Some(session) = self.session.clone() else {
            return;
        };
        for leaving in std::mem::take(&mut self.leaving) {
            match leaving {
                Leaving::Thread(root) => session.update(cx, |s, cx| s.close_thread(root, cx)),
                Leaving::Group(id) => {
                    let shown = matches!(self.right, Some(RightPanel::Group(_)));
                    let held = session
                        .read(cx)
                        .state()
                        .user_group_members
                        .as_ref()
                        .is_some_and(|m| m.id == id);
                    if held && !shown {
                        session.update(cx, |s, cx| s.hide_user_group(cx));
                    }
                }
            }
        }
    }

    /// The window closed: lets go of the thread or member list the right
    /// column shows, and of what a panel still sliding out held.
    pub(crate) fn release_all(&mut self, cx: &mut App) {
        match self.right.take() {
            Some(RightPanel::Thread(t)) => {
                let root = t.panel.read(cx).root().clone();
                self.leaving.push(Leaving::Thread(root));
            }
            Some(RightPanel::Group(p)) => {
                let id = p.panel.read(cx).group_id().clone();
                self.leaving.push(Leaving::Group(id));
            }
            other => self.right = other,
        }
        self.release_leaving(cx);
    }

    /// Opens a centre view: the right column closes entirely (a thread keeps
    /// its draft) and so do the pins.
    pub(crate) fn prepare_centre_view(&mut self, cx: &mut App) {
        self.close_right(cx);
        self.pins = None;
    }
}

/// What a closed panel still shows while it slides out.
pub(crate) enum Leaving {
    Thread(MessageId),
    Group(Arc<str>),
}

/// An open conversation.
pub(crate) struct Chat {
    pub(crate) conversation: ConversationId,
    /// The bookmarks bar under the header, when the provider has bookmarks.
    pub(crate) bookmarks: Option<Entity<BookmarksBar<WorkspaceSession>>>,
    /// The live_call bar above the timeline, when the provider has live_calls.
    pub(crate) live_call: Option<Entity<components::LiveCallBar<WorkspaceSession>>>,
    pub(crate) timeline: Entity<Timeline<WorkspaceSession>>,
    pub(crate) composer: Entity<Composer<WorkspaceSession>>,
    /// The Files tab, while it is the one shown (built on each visit, so it
    /// lists what the store holds then).
    pub(crate) files: Option<Entity<components::FilesTab<WorkspaceSession>>>,
    /// The canvas of the open conversation, asked once when it opened (the
    /// Canvas tab shows only when there is one). Dropped on a switch; no
    /// other conversation's answer is kept.
    pub(crate) canvas: Option<domain::FileId>,
    /// The Canvas tab, while it is the one shown.
    pub(crate) canvas_view: Option<Entity<components::CanvasView<WorkspaceSession>>>,
    /// The Files tab's Forward requests; dropped with the tab.
    pub(crate) files_sub: Option<Subscription>,
    pub(crate) _subs: Vec<Subscription>,
}

/// What fills the right column. Only one at a time.
pub(crate) enum RightPanel {
    Profile(ProfilePane),
    /// A user group: its description and members (read-only).
    Group(GroupPane),
    Details(DetailsPane),
    Thread(ThreadPane),
    /// A view opened by a plugin (`ui.open-panel`).
    Plugin(PluginPane),
}

/// One plugin panel shown in the right column.
pub(crate) struct PluginPane {
    pub(crate) panel: Entity<components::plugin_panel::PluginPanel>,
    pub(crate) _sub: Subscription,
}

impl RightPanel {
    pub(crate) fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        match self {
            RightPanel::Profile(p) => p.panel.focus_handle(cx),
            RightPanel::Group(p) => p.panel.focus_handle(cx),
            RightPanel::Details(p) => p.panel.focus_handle(cx),
            RightPanel::Thread(p) => p.panel.focus_handle(cx),
            RightPanel::Plugin(p) => p.panel.focus_handle(cx),
        }
    }
}

/// Swaps the centre view in `slot` (see `RootView::set_collection`).
pub(crate) fn replace_collection(
    slot: &mut Option<CollectionPane>,
    session: &Entity<WorkspaceSession>,
    sidebar: &Entity<Sidebar<WorkspaceSession>>,
    pane: Option<CollectionPane>,
    cx: &mut App,
) {
    let was_people = matches!(
        slot,
        Some(CollectionPane {
            kind: CollectionKind::People(_),
            ..
        })
    );
    let view = pane.as_ref().and_then(|p| p.kind.sidebar_view());
    *slot = pane;
    let is_people = matches!(
        slot,
        Some(CollectionPane {
            kind: CollectionKind::People(_),
            ..
        })
    );
    if was_people && !is_people {
        session.update(cx, |s, cx| s.clear_directory_watch(cx));
    }
    sidebar.update(cx, |s, cx| s.set_open_view(view, cx));
}

/// The workspace views that fill the centre column.
pub(crate) enum CollectionKind {
    Threads(Entity<ThreadsView<WorkspaceSession>>),
    Later(Entity<SavedView<WorkspaceSession>>),
    Scheduled(Entity<ScheduledView<WorkspaceSession>>),
    Reminders(Entity<RemindersView<WorkspaceSession>>),
    Drafts(Entity<components::DraftsView<WorkspaceSession>>),
    People(Entity<components::PeopleDirectory<WorkspaceSession>>),
    Files(Entity<components::FilesPage<WorkspaceSession>>),
    /// Advanced search, a screen of its own.
    Search(Entity<SearchPanel<WorkspaceSession>>),
    /// The catch-up and its model requests (dropped with it, which cancels them).
    CatchUp(
        Entity<components::catch_up::CatchUpView>,
        Option<crate::catch_up::CatchUpRun>,
    ),
    /// The cross-workspace catch-up and its model requests.
    CatchUpAll(
        Entity<components::catch_up_all::CatchUpAllView>,
        Option<crate::catch_up::CatchUpRun>,
    ),
}

impl CollectionKind {
    /// The sidebar row this view belongs to (a catch-up has none).
    pub(crate) fn sidebar_view(&self) -> Option<components::SidebarView> {
        use components::SidebarView as V;
        match self {
            CollectionKind::Threads(_) => Some(V::Threads),
            CollectionKind::Later(_) => Some(V::Later),
            CollectionKind::Scheduled(_) => Some(V::Scheduled),
            CollectionKind::Reminders(_) => Some(V::Reminders),
            CollectionKind::Drafts(_) => Some(V::Drafts),
            CollectionKind::People(_) => Some(V::People),
            CollectionKind::Files(_) => Some(V::Files),
            CollectionKind::Search(_)
            | CollectionKind::CatchUp(..)
            | CollectionKind::CatchUpAll(..) => None,
        }
    }

    /// The view's focus handle (People: its search field).
    pub(crate) fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        match self {
            CollectionKind::Threads(v) => v.focus_handle(cx),
            CollectionKind::Later(v) => v.focus_handle(cx),
            CollectionKind::Scheduled(v) => v.focus_handle(cx),
            CollectionKind::Reminders(v) => v.focus_handle(cx),
            CollectionKind::Drafts(v) => v.focus_handle(cx),
            CollectionKind::People(v) => v.read(cx).search_focus(cx),
            CollectionKind::Files(v) => v.read(cx).list_focus(cx),
            CollectionKind::Search(v) => v.focus_handle(cx),
            CollectionKind::CatchUp(v, _) => v.focus_handle(cx),
            CollectionKind::CatchUpAll(v, _) => v.focus_handle(cx),
        }
    }

    /// The entity that draws the screen.
    pub(crate) fn entity_id(&self) -> gpui::EntityId {
        match self {
            CollectionKind::Threads(v) => v.entity_id(),
            CollectionKind::Later(v) => v.entity_id(),
            CollectionKind::Scheduled(v) => v.entity_id(),
            CollectionKind::Reminders(v) => v.entity_id(),
            CollectionKind::Drafts(v) => v.entity_id(),
            CollectionKind::People(v) => v.entity_id(),
            CollectionKind::Files(v) => v.entity_id(),
            CollectionKind::Search(v) => v.entity_id(),
            CollectionKind::CatchUp(v, _) => v.entity_id(),
            CollectionKind::CatchUpAll(v, _) => v.entity_id(),
        }
    }

    pub(crate) fn element(&self) -> AnyElement {
        match self {
            CollectionKind::Threads(v) => v.clone().into_any_element(),
            CollectionKind::Later(v) => v.clone().into_any_element(),
            CollectionKind::Scheduled(v) => v.clone().into_any_element(),
            CollectionKind::Reminders(v) => v.clone().into_any_element(),
            CollectionKind::Drafts(v) => v.clone().into_any_element(),
            CollectionKind::People(v) => v.clone().into_any_element(),
            CollectionKind::Files(v) => v.clone().into_any_element(),
            CollectionKind::Search(v) => v.clone().into_any_element(),
            CollectionKind::CatchUp(v, _) => v.clone().into_any_element(),
            CollectionKind::CatchUpAll(v, _) => v.clone().into_any_element(),
        }
    }
}

pub(crate) struct CollectionPane {
    pub(crate) kind: CollectionKind,
    pub(crate) _sub: Subscription,
}

pub(crate) struct PinsPane {
    pub(crate) popover: Entity<PinsPopover<WorkspaceSession>>,
    pub(crate) _sub: Subscription,
}

pub(crate) struct DetailsPane {
    pub(crate) panel: Entity<ChannelDetailsPanel<WorkspaceSession>>,
    pub(crate) _sub: Subscription,
}

pub(crate) struct ProfilePane {
    pub(crate) panel: Entity<ProfilePanel<WorkspaceSession>>,
    pub(crate) _sub: Subscription,
}

pub(crate) struct GroupPane {
    pub(crate) panel: Entity<components::GroupPanel<WorkspaceSession>>,
    pub(crate) _sub: Subscription,
}

pub(crate) struct ThreadPane {
    pub(crate) panel: Entity<ThreadPanel<WorkspaceSession>>,
    pub(crate) _sub: Subscription,
}
