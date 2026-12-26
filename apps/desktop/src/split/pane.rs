//! What one split pane shows: a conversation or a centre view, its pins and
//! its right panel.

use components::{
    BookmarksBar, ChannelDetailsPanel, Composer, PinsPopover, ProfilePanel, RemindersView,
    SavedView, ScheduledView, SearchPanel, Sidebar, ThreadPanel, ThreadsView, Timeline,
};
use domain::ConversationId;
use gpui::{AnyElement, App, Entity, Focusable as _, IntoElement as _, Subscription};

use crate::session::WorkspaceSession;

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

/// `Ready::set_collection` on separate fields, for callers that hold another
/// borrow of the `Ready`.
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
