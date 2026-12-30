//! Main window: rail, sidebar, timeline + composer and a panel placeholder,
//! wired to the active workspace's session.

mod channel_admin;
pub(crate) mod chat_pane;
mod destinations;
mod interact;
mod split_motion;
pub(crate) mod split_popout;
mod split_restore;
mod split_view;
mod split_workspaces;
use split_workspaces::Kept;
pub(crate) use split_workspaces::reveal_pane;

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use components::motion::{self, Slide};
use components::onboarding::{
    Onboarding, OnboardingEvent, ProviderCard, SyncProgress, WorkspaceSync,
};
use components::sign_in::{SignInEvent, SignInScreen};
use components::tour::{Tour, TourEvent, TourKeys, TourLayout};
use components::{
    AggregateEvent, AggregateKind, AggregateTarget, AggregateView, AllMentions, AllScheduled,
    AllUnreads, ChannelDetailsEvent, ChannelDetailsPanel, CollectionEvent, CommandDelegate,
    CommandItem, CommandPalette, Composer, GoBack, GoForward, PickerEvent, PinsPopover,
    ProfilePanel, ProfilePanelEvent, QuickSwitch, RemindersEvent, RemindersView, SavedView,
    ScheduledEvent, ScheduledSource, ScheduledView, Search, SearchPanel, SearchPanelEvent, Sidebar,
    SidebarSource, StatusDialog, StatusDialogEvent, SwitchDelegate, SwitchItem, SwitchTarget,
    ThreadPanel, ThreadPanelEvent, ThreadsView, Timeline,
};
use domain::{ConversationId, DraftKey, MessageId, ProviderError, Session};
use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement, Render, Subscription, Task,
    Window, div, prelude::*, px,
};
use settings::{SettingsStore, WorkspaceKey};
use store::Store;
use themes::ActiveTheme;
use themes::parla_tokens;

use crate::actions::pane;
use crate::actions::{
    DeleteAllData, MarkAllRead, MarkConversationRead, PauseNotifications, PopOutConversation,
    PopOutThread, RebuildCache, RemoveWorkspace, SetStatus, SignInAgain, SignOut, ToggleSidebar,
};
use crate::app_confirm::{self, ConfirmPane};
use crate::expiring_banner::expiring_banner;
use crate::expiry_banner::expiry_banner;
use crate::idle_lock::IdleInput as _;
use crate::nav_history::{NavEntry, NavHistory, Opened};
use crate::providers::ProviderRegistry;
use crate::session::WorkspaceSession;
use crate::session::{SessionEvent, StoreHealth};
use crate::split::pane::{
    Chat, CollectionKind, CollectionPane, DetailsPane, GroupPane, PaneContent, PaneView, PinsPane,
    PluginPane, ProfilePane, RightPanel, ThreadPane, replace_collection,
};
use crate::split::{Axis, PaneId, Tree};
use crate::store_banner::store_banner;
use crate::titlebar;
use crate::toast::ConfigBanner;
use crate::workspaces::{Opening, Workspaces, WorkspacesEvent, WorkspacesHandle};
use components::rail::{
    ActivateWorkspace1, ActivateWorkspace2, ActivateWorkspace3, ActivateWorkspace4,
    ActivateWorkspace5, ActivateWorkspace6, ActivateWorkspace7, ActivateWorkspace8,
    ActivateWorkspace9, NextWorkspace, PreviousWorkspace, RailActions, RailItem,
};
use components::sidebar_handle::{HandleAction, PanelEdgeDrag, SidebarEdgeDrag, SidebarHandle};
use components::sidebar_resize::{DragPreview, PanelWidth, SidebarWidth};
use components::{NextConversation, NextUnread, PrevConversation, PrevUnread};

/// The committed sidebar (chosen width, closed or not), one for the whole
/// app: every main window reads and observes it, and the saved file is
/// app-wide too. A drag in progress stays in its own view.
pub struct SidebarModel {
    width: SidebarWidth,
    panel: PanelWidth,
}

struct SharedSidebar(Entity<SidebarModel>);

impl gpui::Global for SharedSidebar {}

/// The app's sidebar model, created from the saved state on first use.
fn shared_sidebar(cx: &mut App) -> Entity<SidebarModel> {
    if let Some(g) = cx.try_global::<SharedSidebar>() {
        return g.0.clone();
    }
    let width = crate::window_state::saved_sidebar(cx)
        .map(|s| SidebarWidth::restore(s.width.unwrap_or(f32::NAN), s.collapsed))
        .unwrap_or_default();
    let panel = crate::window_state::saved_panel_width(cx)
        .map(PanelWidth::restore)
        .unwrap_or_default();
    let model = cx.new(|_| SidebarModel { width, panel });
    cx.set_global(SharedSidebar(model.clone()));
    model
}

/// Puts the saved draft for conversation `c` into `composer`.
fn restore_draft(
    session: &Entity<WorkspaceSession>,
    composer: &Entity<Composer<WorkspaceSession>>,
    c: &ConversationId,
    cx: &mut App,
) {
    let key = DraftKey {
        conversation: c.clone(),
        thread: None,
    };
    restore_draft_for(session, composer, &key, cx);
}

pub(crate) fn restore_draft_for(
    session: &Entity<WorkspaceSession>,
    composer: &Entity<Composer<WorkspaceSession>>,
    key: &DraftKey,
    cx: &mut App,
) {
    if let Some(d) = session.read(cx).draft(key) {
        composer.update(cx, |c, cx| c.fill_draft(&d, cx));
    }
}

/// Lets `composer` of a main or call window go of its draft. It is saved (see
/// [`store_composer`]); a pop-out of the same draft saves last, so the text
/// also joins what is typed there.
pub(crate) fn leave_composer(
    session: &Entity<WorkspaceSession>,
    composer: &Entity<Composer<WorkspaceSession>>,
    key: DraftKey,
    cx: &mut App,
) {
    let Some(target) = crate::popout::target_showing(session, &key, cx) else {
        return store_composer(session, composer, key, cx);
    };
    let typed = crate::popout::unsaved_draft(&target, cx);
    let (here, own) = match composer.read(cx).unsaved_draft(cx) {
        Some(mine) => (mine.text, true),
        None => (session.read(cx).draft(&key).unwrap_or_default(), false),
    };
    // Nothing unsent here, or only the stored draft and nothing typed there.
    // An empty composer still counts while its editor may save something.
    let empty = here.text.trim().is_empty();
    let editing = composer.read(cx).external_editing();
    if (empty && (!editing || typed.is_none())) || (!empty && !own && typed.is_none()) {
        return store_composer(session, composer, key, cx);
    }
    // An editor open here outlives the composer: it gets the pop-out's text
    // after what it saves.
    if let Some(typed) = typed {
        let there = typed.text.clone();
        let both = split_popout::merged(&here, own, typed);
        composer.update(cx, |c, cx| c.join_external(&there, &both, false, cx));
    }
    store_composer(session, composer, key, cx);
    crate::popout::join_draft(&target, here, own, cx);
}

/// Saves what the user changed in `composer`, which is about to close or show
/// another draft. An editor still open for it is handed on (see
/// `Composer::release_draft`).
pub(crate) fn store_composer(
    session: &Entity<WorkspaceSession>,
    composer: &Entity<Composer<WorkspaceSession>>,
    key: DraftKey,
    cx: &mut App,
) {
    let unsaved = composer.update(cx, |c, cx| c.release_unsaved(cx));
    session.update(cx, |s, cx| s.save_unsaved(key, unsaved, cx));
}

/// "Could not load the workspace: <why>" in the active language.
fn load_failed_text(cx: &App, why: &i18n::LocalizedText) -> String {
    let l = i18n::gpui::localizer(cx);
    t!(l, "shell-load-failed", reason = l.text(why).into_owned()).into_owned()
}

/// Where startup is.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// No account is configured: show the sign-in state.
    NoAccounts,
    Starting,
    Ready,
    /// Stored credentials no longer work.
    Expired,
    /// Why the account could not start, as catalog text rendered per frame.
    Failed(i18n::LocalizedText),
}

/// What a window shows for a workspace whose start ended with `e`.
fn start_error_phase(e: &ProviderError) -> Phase {
    match e {
        ProviderError::SessionExpired => Phase::Expired,
        e => Phase::Failed(crate::error_text::provider_error(e)),
    }
}

/// An action that failed: an error toast, one per `key`.
pub(crate) fn say_failed(key: &'static str, said: String, cx: &mut gpui::App) {
    components::Toasts::upsert(
        cx,
        components::Toast::new(components::ToastKind::Error, said).key(key),
    );
}

/// What the failed start's Retry button does.
pub type OnRetry = Box<dyn Fn(&mut Window, &mut App)>;

/// The error strip of a workspace that could not start, with a Retry button
/// when `on_retry` can start it again.
pub fn start_failed_strip(
    cx: &App,
    text: &str,
    on_retry: Option<OnRetry>,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.theme().colors();
    let strip = error_strip(colors, parla_tokens(cx.theme()).danger_soft, text);
    let Some(on_retry) = on_retry else {
        return strip;
    };
    strip.child(components::controls::on_activate_app(
        components::controls::compact(components::controls::button(
            "retry-start",
            t!(cx, "shell-retry").to_string(),
            components::controls::ButtonKind::Secondary,
            true,
            colors,
        ))
        .flex_none()
        .debug_selector(|| "retry-start".into()),
        on_retry,
    ))
}

/// A visible one-line error strip: danger-soft ground, a bold title then plain
/// text (split at the first colon), room for an action after it.
pub fn error_strip(
    colors: &themes::ThemeColors,
    soft: gpui::Hsla,
    text: &str,
) -> gpui::Stateful<gpui::Div> {
    let (title, rest) = match text.split_once(": ") {
        Some((t, r)) => (format!("{t}:"), Some(r.to_string())),
        None => (text.to_string(), None),
    };
    div()
        .id("error-banner")
        .debug_selector(|| "error-banner".into())
        .flex()
        .items_center()
        .gap(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_6)
        .py(themes::metrics::SPACE_5)
        .bg(soft)
        .text_color(colors.text)
        .text_size(themes::metrics::font_size_md())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_x(themes::metrics::SPACE_2)
                .child(
                    div()
                        .font_weight(themes::metrics::font_weight_bold())
                        .child(title),
                )
                .children(rest),
        )
}

/// An overlay's full-window scrim: centres its child at the top.
/// The notice for a plugin turned off at launch (see
/// [`crate::plugins::safe_mode`]): Turn it back on writes its switch on,
/// Open plugin settings opens the Plugins page; either closes it.
fn plugin_off_dialog(
    plugin: crate::plugins::safe_mode::TurnedOff,
    window: &Window,
    cx: &App,
) -> AnyElement {
    use crate::plugins::safe_mode;
    let (on_id, settings_id, close_id) = (plugin.id.clone(), plugin.id.clone(), plugin.id);
    safe_mode::render(
        &plugin.name,
        safe_mode::NoticeActions {
            turn_on: Box::new(move |window, cx| {
                safe_mode::turn_back_on(&on_id, cx);
                window.refresh();
            }),
            open_settings: Box::new(move |window, cx| {
                safe_mode::dismiss(&settings_id, cx);
                crate::app_state::open_settings_page(cx, crate::settings_window::Page::Plugins);
                window.refresh();
            }),
            close: Box::new(move |window, cx| {
                safe_mode::dismiss(&close_id, cx);
                window.refresh();
            }),
        },
        window,
        cx,
    )
}

fn scrim(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .occlude()
}

pub(crate) fn thread_key(root: &MessageId) -> DraftKey {
    DraftKey {
        conversation: root.conversation.clone(),
        thread: Some(root.ts.clone()),
    }
}

/// The running call's pill and what it listens to. It is all the main window
/// draws of a call: the video lives in the call window and the mini window.
struct CallPillHost {
    pill: Entity<components::CallPill>,
    _subs: [Subscription; 2],
}

/// A major pane focus can move to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Rail,
    Sidebar,
    Timeline,
    Composer,
    RightPanel,
}

/// The window's own part of the shown workspace; what its panes show is in
/// their [`PaneView`].
struct Ready {
    session: Entity<WorkspaceSession>,
    sidebar: Entity<Sidebar<WorkspaceSession>>,
    _sub: Subscription,
    _events: Subscription,
    _sidebar_events: Subscription,
}

/// The right column as last drawn, for its slide out.
struct PanelExit {
    session: gpui::EntityId,
    view: gpui::AnyView,
    focus: gpui::FocusHandle,
    width: gpui::Pixels,
}

/// The status dialog, over the window.
struct StatusPane {
    dialog: Entity<StatusDialog>,
    _sub: Subscription,
}

/// The profile editor, over the window.
struct ProfileEditorPane {
    dialog: Entity<components::ProfileEditor<WorkspaceSession>>,
    _sub: Subscription,
}

struct AggregatePane {
    kind: AggregateKind,
    view: Entity<AggregateView<Workspaces>>,
    _sub: Subscription,
}

/// The open notification menu (rail, sidebar row or header), at a point.
struct MenuPane {
    menu: Entity<components::NotifyMenu<WorkspaceSession>>,
    at: gpui::Point<gpui::Pixels>,
    /// The button that opened it, when that button toggles it.
    button: Option<MenuButton>,
    _sub: Subscription,
}

/// A button that toggles the shared menu: a press on it while its menu is
/// open closes the menu instead of opening it again
/// (`components::menu_toggle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuButton {
    /// The header's conversation title.
    Title,
    /// The header's bell (notification controls).
    Notify,
    /// The header's More.
    More,
    /// The sidebar's workspace name.
    Workspace,
    /// The titlebar's bell (pause notifications).
    Pause,
}

struct SwitcherPane {
    picker: Entity<components::QuickSwitcher>,
    /// Channels the provider's browse found for the typed text, the user
    /// not in them (one page, replaced by each search).
    found: Vec<domain::Conversation>,
    /// The text the last browse was for.
    query: String,
    /// The wait for the typing to settle; a new keystroke drops it.
    pending: Option<Task<()>>,
    /// Whether typed text asks the provider for channels, and for people.
    browse: bool,
    people: bool,
    /// The requests on their way; a newer query aborts them.
    loading: Vec<futures::future::AbortHandle>,
    _sub: Subscription,
    _observe: Option<Subscription>,
    /// Watches for ">" to hand over to the command palette.
    _commands: Subscription,
}

struct ShortcutsSheetPane {
    sheet: Entity<components::shortcuts_sheet::ShortcutsSheet>,
    previous_focus: Option<gpui::FocusHandle>,
    _sub: Subscription,
}

struct CommandPalettePane {
    picker: Entity<CommandPalette>,
    previous_focus: Option<gpui::FocusHandle>,
    _sub: Subscription,
}

/// The encrypted store, when the app runs with one (`main`); sessions open it
/// per workspace. Tests that pass a plain `Store` leave it unset.
pub struct SqliteHandle(pub store_sqlite::SqliteStore);

impl gpui::Global for SqliteHandle {}

struct SignInWindowState {
    handle: gpui::WindowHandle<crate::sign_in_window::SignInWindow>,
    screen: Entity<SignInScreen>,
    /// The Welcome and provider screens ahead of the sign-in, when it has them.
    onboarding: Option<Entity<Onboarding>>,
    /// What the shown sign-in screen reports; replaced with the screen when
    /// the provider picker moves to another provider.
    events: Subscription,
    _subs: Vec<Subscription>,
}

impl crate::forward::ForwardHost for RootView {
    fn forward_slot(&mut self) -> &mut Option<crate::forward::ForwardPane> {
        &mut self.forward
    }
    fn forward_return_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        let chat = self.shown(cx).chat.as_ref()?;
        Some(match &chat.files {
            Some(files) => files.read(cx).focus_handle(),
            None => chat.composer.read(cx).focus_handle(cx),
        })
    }
}

impl crate::delete_confirm::DeleteConfirmHost for RootView {
    fn delete_confirm_slot(&mut self) -> &mut Option<crate::delete_confirm::DeleteConfirm> {
        &mut self.delete_confirm
    }
}

impl app_confirm::ConfirmHost for RootView {
    fn confirm_slot(&mut self) -> &mut Option<ConfirmPane<Self>> {
        &mut self.app_confirm
    }

    fn focus_after_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_chat_or_root(window, cx);
    }
}

/// The empty-channel intro's Add people and Set a topic cards for `c`. Both
/// need channel admin; each opens its dialog over this window.
fn channel_intro_actions(
    can_admin: bool,
    c: ConversationId,
    cx: &mut Context<RootView>,
) -> components::ChannelIntroActions {
    if !can_admin {
        return components::ChannelIntroActions::default();
    }
    let root = cx.entity().downgrade();
    let add_people: components::ChannelIntroAction = {
        let (root, c) = (root.clone(), c.clone());
        Rc::new(move |window: &mut Window, cx: &mut App| {
            root.update(cx, |this, cx| this.invite_people(c.clone(), window, cx))
                .ok();
        })
    };
    let set_topic: components::ChannelIntroAction =
        Rc::new(move |window: &mut Window, cx: &mut App| {
            root.update(cx, |this, cx| this.edit_channel(c.clone(), window, cx))
                .ok();
        });
    components::ChannelIntroActions {
        add_people: Some(add_people),
        set_topic: Some(set_topic),
    }
}

pub struct RootView {
    phase: Phase,
    ready: Option<Ready>,
    /// The sidebar of each workspace a pane shows: focus swaps them.
    sidebars: HashMap<gpui::EntityId, Entity<Sidebar<WorkspaceSession>>>,
    /// The sessions only unfocused panes show.
    beside: Vec<split_workspaces::Beside>,
    /// The sessions told what the panes of this split window show.
    held: Vec<Entity<WorkspaceSession>>,
    /// The split layout.
    tree: Tree,
    /// The panes as last given to the window file.
    saved_panes: Option<crate::split::saved::SavedPanes>,
    /// The pane divider under the held button.
    divider_press: Option<split_view::DividerPress>,
    pane_drag: Option<split_view::PaneDrag>,
    /// The panes on their way in or out.
    slides: split_motion::Slides,
    /// The screens and threads told which workspace their header names.
    named_views: Vec<gpui::EntityId>,
    /// What each leaf of `tree` shows.
    panes: HashMap<PaneId, Entity<PaneView>>,
    /// Every workspace session; the view shows the one of its window.
    workspaces: Entity<Workspaces>,
    /// This main window: the manager knows which workspace it shows.
    window_id: gpui::WindowId,
    _workspaces_sub: Subscription,
    /// Back and forward, and the recent list of the quick switcher.
    nav: NavHistory,
    /// The entry back or forward is moving to; visits on the way are not recorded.
    nav_target: Option<NavEntry>,
    switcher: Option<SwitcherPane>,
    status: Option<StatusPane>,
    app_form: Option<interact::AppFormPane>,
    profile_editor: Option<ProfileEditorPane>,
    /// The open delete-message confirmation, if any.
    delete_confirm: Option<crate::delete_confirm::DeleteConfirm>,
    forward: Option<crate::forward::ForwardPane>,
    /// The open confirmation for a destructive action (remove a workspace,
    /// delete all data), if any.
    app_confirm: Option<ConfirmPane<Self>>,
    /// The open channel admin dialog (create, browse, edit, invite, confirm).
    admin: Option<channel_admin::AdminPane>,
    /// The open cross-workspace view (All unreads, mentions or scheduled).
    aggregate: Option<AggregatePane>,
    menu: Option<MenuPane>,
    /// The press that is starting closed the menu of a toggling button from
    /// outside: that button leaves it closed (`components::menu_toggle`).
    menu_just_closed: components::menu_toggle::JustClosed<MenuButton>,
    /// The sidebar's width as the user set it, and whether it is closed
    /// (shared by every main window).
    sidebar_model: Entity<SidebarModel>,
    _sidebar_sub: Subscription,
    _sidebar_locale_sub: Subscription,
    /// Where the edge drag in progress was grabbed, from the edge.
    sidebar_grab: gpui::Pixels,
    /// What the edge drag in progress would do when released; `None` when
    /// no drag runs. The view repaints per move only while this is set.
    sidebar_drag: Option<DragPreview>,
    /// The width the side panel's edge drag previews; `None` when none runs.
    panel_drag: Option<gpui::Pixels>,
    /// The side panel as last drawn, kept so it can slide out after it closed;
    /// dropped once it has.
    panel_exit: Option<PanelExit>,
    /// The last frame drew no side panel column: the window was split or an
    /// all-workspaces view covered it. What comes back was open all along.
    panel_covered: bool,
    /// The split pane a thread is about to cover: what it takes meanwhile is
    /// not on screen ([`Self::navigate_thread`]).
    thread_coming: Option<PaneId>,
    sidebar_labels: components::sidebar_handle::SidebarLabels,
    /// Closed (`false`) or opened (`true`) by the last change, for the live
    /// region; `None` until the sidebar first changes state.
    sidebar_announce: Option<bool>,
    command_palette: Option<CommandPalettePane>,
    shortcuts_sheet: Option<ShortcutsSheetPane>,
    /// Focus of the window itself, so window-level keys (the quick switcher,
    /// back and forward) work before any conversation is open.
    focus: gpui::FocusHandle,
    /// Keeps the window buttons centred in the title bar.
    lights: titlebar::Lights,
    /// Focus handle for the workspace rail pane.
    rail_focus: gpui::FocusHandle,
    registry: ProviderRegistry,
    /// New message picked a person without a direct message: waiting for the
    /// provider to open one (workspace, person, name for a failure notice).
    /// Each with the pane split off for it, removed if it cannot open.
    pending_dms: Vec<(WorkspaceKey, domain::UserId, String, Option<PaneId>)>,
    /// A group message was asked for and the provider has not answered.
    pending_group: bool,
    /// The account being shown (or being signed in again).
    account: Option<WorkspaceKey>,
    /// Sign-in shown in the main window: only when there is no account yet.
    sign_in: Option<(Entity<SignInScreen>, Subscription)>,
    /// Sign-in in its own window (add a workspace, sign in again).
    sign_in_window: Option<SignInWindowState>,
    /// The sign-in window was asked for and is still opening.
    sign_in_window_opening: bool,
    /// First-run screens around the main window's sign-in: Welcome, the
    /// provider picker and the first-sync progress.
    onboarding: Option<(Entity<Onboarding>, Subscription)>,
    /// Workspaces the first-sync screen waits for, those that could not
    /// start, and the observers of their sessions' progress.
    first_sync: Vec<WorkspaceKey>,
    first_sync_failed: Vec<WorkspaceKey>,
    first_sync_subs: Vec<Subscription>,
    /// The first-run tour over the main window.
    tour: Option<(Entity<Tour>, Subscription)>,
    /// Painted bounds of the rail and sidebar, which the tour spotlights.
    tour_targets: components::tour::TourTargets,
    /// Hit chosen in the search panel, revealed once its conversation is shown.
    pending_reveal: Option<(WorkspaceKey, MessageId)>,
    /// The rail's workspace icon, from the provider's persisted account row.
    rail_icon: Option<domain::ImageRef>,
    /// The rail's own avatar, kept while its session, name and presence stay
    /// the same, so a redraw builds nothing for it.
    rail_self: Option<RailSelfCache>,
    /// The rail's callbacks, built once.
    rail_actions: Option<RailActions>,
    /// The rail badges and unread bars that are moving.
    rail_motion: components::badge_motion::RailMotion,
    /// The titlebar's callbacks, built once, and its labels, rebuilt when the
    /// language or the workspace name changes.
    titlebar_cache: Option<TitlebarCache>,
    /// The header's callbacks for the shown session, built once per session.
    header_fns: std::cell::RefCell<Option<(gpui::EntityId, components::HeaderActions)>>,
    /// What the header's row left out when it was last drawn, for More.
    header_dropped: std::cell::Cell<components::HeaderDropped>,
    /// The workspace name and whether it was online when the icon was last read:
    /// the icon is read again when either changes (the provider refreshes the
    /// row in the background after it connects), not on every frame.
    rail_probe: Option<(Arc<str>, bool)>,
    /// Observers of the background workspaces: they redraw the rail only when
    /// a badge (mentions, unread, expired, lean) changes.
    rail_subs: Vec<Subscription>,
    rail_marks: std::collections::HashMap<WorkspaceKey, (u32, bool, bool, bool, bool, bool)>,
    /// Per-workspace `accent` colours, read again when the settings change.
    rail_accents: Option<(
        u64,
        std::collections::HashMap<WorkspaceKey, Option<gpui::Hsla>>,
    )>,
    /// The call bar while a call runs.
    call_pill: Option<CallPillHost>,
    /// Focus for the lock screen's Unlock while the idle lock is on.
    lock_focus: Option<gpui::FocusHandle>,
    _plugin_ui_sub: Option<Subscription>,
}

/// Registers the navigation actions that need no window or focus
/// (`PrevUnread`, `NextConversation`, `PrevConversation`) once for the app,
/// so the root view's render does not pay a listener for each per frame.
pub fn register_actions(cx: &mut gpui::App) {
    fn root(cx: &mut gpui::App, f: impl FnOnce(&mut RootView, &mut Context<RootView>) + 'static) {
        // The key window; with none active (headless tests) the first main window.
        let root = cx
            .active_window()
            .and_then(|w| w.downcast::<RootView>())
            .or_else(|| cx.windows().iter().find_map(|w| w.downcast::<RootView>()));
        if let Some(root) = root {
            cx.defer(move |cx| {
                let _ = root.update(cx, |this, _, cx| f(this, cx));
            });
        }
    }
    cx.on_action(|_: &PrevUnread, cx| root(cx, |this, cx| this.prev_unread(cx)));
    cx.on_action(|_: &NextConversation, cx| root(cx, |this, cx| this.step_conversation(true, cx)));
    cx.on_action(|_: &PrevConversation, cx| root(cx, |this, cx| this.step_conversation(false, cx)));
    split_view::register_actions(cx);
}

impl RootView {
    /// Starts every registered account; the last active one is shown. Test
    /// helper: the app creates its workspaces first and calls
    /// [`RootView::with_workspaces`].
    #[doc(hidden)]
    pub fn new(
        registry: &ProviderRegistry,
        store: Arc<dyn Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspaces = cx.new(|cx| Workspaces::new(registry, store, cx));
        Self::with_workspaces(registry, workspaces, window, cx)
    }

    /// Like [`RootView::new`] over a manager that already exists (headless mode
    /// creates it before any window). Starts it unless it was started.
    pub fn with_workspaces(
        registry: &ProviderRegistry,
        workspaces: Entity<Workspaces>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_workspaces_on(registry, workspaces, None, window, cx)
    }

    /// [`RootView::with_workspaces`] for a main window that shows `workspace`
    /// (New Window, Open Workspace in New Window); `None`: the active one.
    pub fn with_workspaces_on(
        registry: &ProviderRegistry,
        workspaces: Entity<Workspaces>,
        workspace: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.subscribe_in(&workspaces, window, |this, _, ev, window, cx| {
            this.on_workspaces(ev, window, cx)
        });
        cx.set_global(WorkspacesHandle(workspaces.clone()));
        // Re-check notification permission when the window comes back to the
        // front (the user may have changed it in System Settings).
        crate::notifications::watch_activation(window, cx);
        // Theme mode System follows the OS going light or dark while running.
        crate::app_state::follow_system_appearance(window, cx);
        // A click on an expired-session notification takes the same route as
        // the banner's "Sign in again" button, for the workspace that expired.
        if let Some(hub) = cx.try_global::<crate::notifications::Notifications>() {
            let weak = cx.weak_entity();
            hub.set_sign_in_opener(Rc::new(move |ws, cx| {
                if let Some(root) = weak.upgrade() {
                    root.update(cx, |this, cx| this.sign_in_again_for(ws, cx));
                }
            }));
        }
        let sidebar_model = shared_sidebar(cx);
        let sidebar_sub = cx.observe(&sidebar_model, |_, _, cx| cx.notify());
        let sidebar_locale_sub = cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.sidebar_labels = components::sidebar_handle::SidebarLabels::new(cx);
            cx.notify();
        });
        let tree = Tree::new();
        let mut this = Self {
            phase: Phase::NoAccounts,
            lights: Default::default(),
            ready: None,
            panes: HashMap::from([(tree.focused(), cx.new(PaneView::new))]),
            tree,
            saved_panes: None,
            divider_press: None,
            pane_drag: None,
            slides: Default::default(),
            named_views: Vec::new(),
            workspaces: workspaces.clone(),
            window_id: window.window_handle().window_id(),
            sidebars: HashMap::new(),
            beside: Vec::new(),
            held: Vec::new(),
            _workspaces_sub: sub,
            nav: NavHistory::new(),
            nav_target: None,
            switcher: None,
            status: None,
            app_form: None,
            profile_editor: None,
            delete_confirm: None,
            forward: None,
            app_confirm: None,
            admin: None,
            aggregate: None,
            menu: None,
            menu_just_closed: Default::default(),
            sidebar_model,
            _sidebar_sub: sidebar_sub,
            _sidebar_locale_sub: sidebar_locale_sub,
            sidebar_grab: themes::metrics::SPACE_0,
            sidebar_drag: None,
            panel_drag: None,
            panel_exit: None,
            panel_covered: false,
            thread_coming: None,
            sidebar_labels: components::sidebar_handle::SidebarLabels::new(cx),
            sidebar_announce: None,
            command_palette: None,
            shortcuts_sheet: None,
            focus: cx.focus_handle(),
            rail_focus: cx.focus_handle(),
            registry: registry.clone(),
            pending_dms: Vec::new(),
            pending_group: false,
            account: None,
            sign_in: None,
            sign_in_window: None,
            sign_in_window_opening: false,
            onboarding: None,
            first_sync: Vec::new(),
            first_sync_failed: Vec::new(),
            first_sync_subs: Vec::new(),
            tour: None,
            tour_targets: Default::default(),
            pending_reveal: None,
            rail_icon: None,
            rail_self: None,
            rail_actions: None,
            rail_motion: Default::default(),
            titlebar_cache: None,
            header_fns: Default::default(),
            header_dropped: Default::default(),
            rail_probe: None,
            rail_subs: Vec::new(),
            rail_marks: Default::default(),
            call_pill: None,
            rail_accents: None,
            lock_focus: None,
            _plugin_ui_sub: None,
        };
        // Panes, their screens and threads, and the workspaces they are of all
        // change with a notify of the window.
        cx.observe_self(|this, cx| this.name_pane_views(cx))
            .detach();
        // A plugin's `ui.open-panel` arrives on the UI thread through the
        // plugin UI entity; the root shows that panel in the right column.
        if let Some(handle) = cx.try_global::<crate::plugins::ui::PluginUiHandle>() {
            let ui = handle.0.clone();
            this._plugin_ui_sub = Some(cx.subscribe_in(
                &ui,
                window,
                |this, ui, event: &crate::plugins::ui::PluginUiEvent, window, cx| {
                    this.on_plugin_ui(ui, event, window, cx);
                },
            ));
        }
        // The idle lock covers the window while it is on.
        if let Some(h) = cx.try_global::<crate::idle_lock::IdleLockHandle>() {
            cx.observe(&h.0.clone(), |_, _, cx| cx.notify()).detach();
        }
        // The ring banner appears and goes with the active ring.
        if let Some(r) = cx.try_global::<crate::ringer::Ringer>() {
            cx.observe(&r.state(), |_, _, cx| cx.notify()).detach();
        }
        // The call pill appears and goes with the call (no timer: the manager
        // notifies on each change). A change inside a running call (speaking,
        // mute, people) repaints the pill alone, not this whole view.
        if let Some(m) = cx.try_global::<crate::call_manager::CallManagerHandle>() {
            cx.observe(&m.0.clone(), |this, _, cx| this.call_changed(cx))
                .detach();
        }
        // Provider text (errors, the unofficial notice) renders from the
        // provider's own catalog.
        registry.register_catalogs(cx);
        // Closing the window keeps the app in the menu bar while the icon is on.
        crate::tray::Tray::guard_window(window, cx);
        // Quit saves the open drafts and waits for the store to have them.
        cx.on_app_quit(|this, cx| this.save_drafts(cx)).detach();
        // Nobody looks at a workspace while the window is not presented
        // (covered, minimised, hidden, display asleep): lean timers run. Focus
        // is not looking: a visible window behind another app stays awake.
        // The window may already be hidden at this point (a start with the
        // icon on opens it later), so sync before observing changes.
        let (visible, handle) = (window.is_visible(), window.window_handle());
        this.workspaces
            .update(cx, |w, cx| w.add_window(handle, workspace, visible, cx));
        cx.observe_self(Self::save_panes).detach();
        // Closed: its workspace is no longer looked at here. Main windows are
        // unique per workspace, so no other main window owns these pane holds.
        let id = this.window_id;
        cx.on_release(move |this, cx| {
            for view in std::mem::take(&mut this.named_views) {
                components::pane_workspace::set(view, None, cx);
            }
            for pane in this.panes.values() {
                pane.update(cx, |p, cx| p.release_all(cx));
            }
            let mut sessions = std::mem::take(&mut this.held);
            if let Some(session) = this.workspaces.read(cx).session_in(id)
                && !sessions.contains(&session)
            {
                sessions.push(session);
            }
            for session in sessions {
                session.update(cx, |s, cx| {
                    s.set_selected_beside(false);
                    s.show_in_panes(None, Vec::new(), cx);
                });
            }
            this.workspaces.update(cx, |w, cx| w.remove_window(id, cx));
        })
        .detach();
        // The window in front decides the active workspace (tray, next launch).
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                let id = this.window_id;
                this.workspaces.update(cx, |w, cx| w.window_focused(id, cx));
            }
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, _, cx| {
            let (visible, id) = (visibility.is_visible(), this.window_id);
            this.workspaces
                .update(cx, |w, cx| w.set_window_visible_in(id, visible, cx));
            if !visible {
                // No frames are drawn, so a panel sliding out would hold on.
                this.panel_exit = None;
                for pane in this.panes.values() {
                    pane.update(cx, |p, cx| p.release_leaving(cx));
                }
            } else {
                // Back from sleep or a hidden window: due local schedules go out.
                let sessions: Vec<_> = this.workspaces.read(cx).sessions().cloned().collect();
                for s in &sessions {
                    s.update(cx, |s, cx| s.local_tick(cx));
                }
                // The disk may have filled or emptied while away; the store
                // lets one read through per five minutes.
                if let Some(s) = sessions.first() {
                    s.update(cx, |s, cx| s.check_store_usage(cx));
                }
                // The header's local time of a direct message peer is read at
                // paint: show the current one when the window comes back.
                cx.notify();
            }
        })
        .detach();
        if registry.accounts().is_empty() {
            this.show_sign_in(true, window, cx);
            return this;
        }
        this.phase = Phase::Starting;
        if !workspaces.read(cx).is_started() {
            workspaces.update(cx, |w, cx| w.start_all(cx));
        }
        this.account = workspaces.read(cx).shown_in(this.window_id).cloned();
        // Sessions that started, or failed to, before this window existed are
        // shown now.
        let settled = {
            let w = workspaces.read(cx);
            w.sessions().next().is_some()
                || this
                    .account
                    .as_ref()
                    .is_some_and(|k| w.start_error(k).is_some())
        };
        if settled {
            this.sync_active(window, cx);
        } else {
            this.sync_title(window, cx);
        }
        this
    }

    /// Moves the plugin panel in the right column into a window of its own.
    /// Called from the panel's own subscription, inside an update of this
    /// view: the pane (and that subscription) is dropped once it returned.
    fn pop_out_plugin(&mut self, view: &client_plugin_view::ViewId, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let this = cx.weak_entity();
        let shown = view.clone();
        match crate::plugin_window::pop_out(view, &session, cx, move |opened, cx| {
            // No window: the panel stays where it is.
            if opened.is_some() {
                let _ = this.update(cx, |this, cx| this.finish_pop_out_plugin(&shown, cx));
            }
        }) {
            // The window shows up in a later turn; `finish_pop_out_plugin` follows.
            crate::plugin_window::PopOut::Opening => {}
            crate::plugin_window::PopOut::Existing(_) => self.finish_pop_out_plugin(view, cx),
            crate::plugin_window::PopOut::Nothing => {}
        }
    }

    /// Tells the plugin web views which panel is docked in the right column
    /// and whether an overlay (menu, dialog, switcher) covers the window.
    fn sync_plugin_web(&self, covered: bool, window: &Window, cx: &App) {
        let Some(handle) = cx.try_global::<crate::plugins::ui::PluginUiHandle>() else {
            return;
        };
        if self.ready.is_none() {
            return;
        }
        // The aggregate pane takes the right column's place: no page shows.
        // One per window, in whichever pane. A pane the zoom hides shows none:
        // a native page would stay above the zoomed one.
        let zoomed = self.tree.zoomed();
        let shown = (self.panes.iter())
            .filter(|(id, _)| zoomed.is_none_or(|zoomed| zoomed == **id))
            .find_map(|(_, p)| match &p.read(cx).right {
                Some(RightPanel::Plugin(p)) => Some(p.panel.read(cx).view_id()),
                _ => None,
            })
            .filter(|_| self.aggregate.is_none());
        let covered = covered
            || self.tour.is_some()
            || self.switcher.is_some()
            || self.status.is_some()
            || self.delete_confirm.is_some()
            || self.app_confirm.is_some()
            || self.admin.is_some()
            || self.menu.is_some()
            || self.command_palette.is_some()
            || self.shortcuts_sheet.is_some();
        handle
            .0
            .read(cx)
            .sync_web(window.window_handle().window_id(), shown, covered, cx);
    }

    /// The pane whose right column holds the plugin panel `view`.
    fn plugin_pane(&self, view: &client_plugin_view::ViewId, cx: &App) -> Option<PaneId> {
        self.tree.leaves().find(|id| {
            matches!(&self.panes[id].read(cx).right,
                Some(RightPanel::Plugin(p)) if p.panel.read(cx).view_id() == view)
        })
    }

    /// The session the panel `view` talks to: its pane's, not the window's.
    fn plugin_session(
        &self,
        view: &client_plugin_view::ViewId,
        cx: &App,
    ) -> Option<Entity<WorkspaceSession>> {
        match self.plugin_pane(view, cx) {
            Some(id) => self.pane_session(id, cx),
            None => self.ready.as_ref().map(|r| r.session.clone()),
        }
    }

    /// The panel of `view` has its window: the right column lets it go.
    fn finish_pop_out_plugin(&mut self, view: &client_plugin_view::ViewId, cx: &mut Context<Self>) {
        if let Some(id) = self.plugin_pane(view, cx) {
            let right = self.panes[&id].update(cx, |p, cx| {
                cx.notify();
                p.right.take()
            });
            cx.defer(move |_| drop(right));
        }
        cx.notify();
    }

    /// Shows, updates or removes a panel a plugin opened.
    fn on_plugin_ui(
        &mut self,
        ui: &Entity<crate::plugins::ui::PluginUi>,
        event: &crate::plugins::ui::PluginUiEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::plugins::ui::PluginUiEvent;
        match event {
            PluginUiEvent::Open(view) => {
                let Some(panel) = ui.read(cx).panel(view).cloned() else {
                    return;
                };
                let id = view.clone();
                let panel_ref = panel.downgrade();
                // The callback already runs inside an update of this view:
                // use `this`, never a second update through a handle.
                let sub = cx.subscribe(&panel, move |this, _, ev, cx| {
                    use components::plugin_panel::PluginPanelEvent;
                    let session = this.plugin_session(&id, cx);
                    match ev {
                        PluginPanelEvent::Close => {
                            if let Some(session) = session {
                                session.update(cx, |s, cx| {
                                    s.plugin_view_event(
                                        &id,
                                        client_plugin_view::ViewEvent::Closed,
                                        cx,
                                    )
                                });
                            }
                            if let Some(handle) = cx
                                .try_global::<crate::plugins::ui::PluginUiHandle>()
                                .cloned()
                            {
                                handle.0.update(cx, |u, cx| u.close(&id, cx));
                            }
                            cx.notify();
                        }
                        PluginPanelEvent::View(ev) => {
                            let event = ev.clone();
                            let ticket = panel_ref
                                .read_with(cx, |p, _| p.event_ticket())
                                .unwrap_or(None);
                            let done = crate::plugin_window::panel_done(panel_ref.clone(), ticket);
                            if let Some(session) = session {
                                session.update(cx, |s, cx| {
                                    s.plugin_view_event_then(&id, event, Some(done), cx)
                                });
                            } else {
                                // No session can take the event: the panel
                                // must not stay busy.
                                cx.defer(move |cx| done(Ok(()), cx));
                            }
                        }
                        PluginPanelEvent::Cancel => crate::plugin_window::cancel_view(&id, cx),
                        PluginPanelEvent::PopOut => this.pop_out_plugin(&id, cx),
                        PluginPanelEvent::Permissions => crate::app_state::open_settings_page(
                            cx,
                            crate::settings_window::Page::Plugins,
                        ),
                    }
                });
                if self.ready.is_some() {
                    self.close_other_plugin_panels(view, cx);
                    self.close_right(cx);
                    let right = RightPanel::Plugin(PluginPane { panel, _sub: sub });
                    self.in_pane(cx, |p, _| p.right = Some(right));
                }
                cx.notify();
            }
            PluginUiEvent::OpenWindow {
                view,
                width,
                height,
            } => {
                let session = self.ready.as_ref().map(|r| r.session.clone());
                crate::plugin_window::open_plugin_window(
                    view,
                    *width,
                    *height,
                    session.as_ref(),
                    cx,
                );
            }
            PluginUiEvent::Changed(_) => cx.notify(),
            PluginUiEvent::Refresh(view) => {
                let event = client_plugin_view::ViewEvent::Refresh;
                let id = view.clone();
                if let Some(session) = self.plugin_session(&id, cx) {
                    session.update(cx, |s, cx| s.plugin_view_event(&id, event, cx));
                }
            }
            PluginUiEvent::Closed(view) => {
                if let Some(id) = self.plugin_pane(view, cx) {
                    // The panel had the keyboard: the composer takes it
                    // back, so typing goes on where the user was.
                    let pane = self.panes[&id].clone();
                    let had_focus = pane
                        .read(cx)
                        .right
                        .as_ref()
                        .is_some_and(|r| r.focus_handle(cx).contains_focused(window, cx));
                    pane.update(cx, |p, cx| {
                        p.right = None;
                        cx.notify();
                    });
                    if had_focus {
                        self.focus_chat_or_root(window, cx);
                    }
                }
                cx.notify();
            }
        }
    }

    /// Reacts to the manager: shows the active session, reports a failed start
    /// of the active workspace.
    fn on_workspaces(&mut self, ev: &WorkspacesEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            WorkspacesEvent::Changed | WorkspacesEvent::Activated(..) => {
                // Picking a workspace (rail, keys) leaves the cross-workspace
                // view of the window that switched.
                if let WorkspacesEvent::Activated(_, w) = ev
                    && w.is_none_or(|w| w == self.window_id)
                {
                    self.aggregate = None;
                }
                self.sync_active(window, cx);
                if !self.first_sync.is_empty() {
                    self.watch_first_sync(cx);
                    // Showing the session moved the focus; the first-sync
                    // screen keeps it for Enter.
                    if let Some((ob, _)) = &self.onboarding {
                        window.focus(&ob.read(cx).focus_handle_for(cx), cx);
                    }
                }
            }
            WorkspacesEvent::Renamed => self.sync_title(window, cx),
            WorkspacesEvent::LatePrompt(key) => self.ask_late(key.clone(), window, cx),
            WorkspacesEvent::UnknownProvider(key) => {
                crate::log::error(&format!("unknown provider {}", key.provider.0));
                self.phase = Phase::Failed(
                    i18n::LocalizedText::new("parla", "shell-unknown-provider")
                        .with("provider", key.provider.0.clone()),
                );
                // Keep sign-in reachable so a new account can replace it.
                if self.sign_in.is_none() {
                    self.show_sign_in(false, window, cx);
                }
                cx.notify();
            }
            WorkspacesEvent::StartFailed(key, e) => {
                if self.first_sync.contains(key) && !self.first_sync_failed.contains(key) {
                    self.first_sync_failed.push(key.clone());
                    self.refresh_first_sync(cx);
                }
                // Expired while Parla was closed: no session ever ran, so tell
                // the user here (the hub dedupes per workspace).
                if matches!(e, ProviderError::SessionExpired)
                    && let Some(hub) = cx
                        .try_global::<crate::notifications::Notifications>()
                        .cloned()
                {
                    let notice = crate::notifications::Notifications::expired_notice(key, "", cx);
                    hub.session_expired(notice, cx);
                }
                if self.account.as_ref() != Some(key) {
                    crate::log::error(&format!("start failed for a background workspace: {e}"));
                    // An unfocused pane of it says so.
                    cx.notify();
                    return;
                }
                match e {
                    ProviderError::SessionExpired => {
                        crate::log::info("session expired at start");
                    }
                    e => crate::log::error(&format!("start failed: {e}")),
                }
                self.phase = start_error_phase(e);
                cx.notify();
            }
            WorkspacesEvent::Restored => {
                // The welcome screen opened when no workspace was left.
                if self.phase == Phase::NoAccounts {
                    self.sign_in = None;
                    self.end_onboarding();
                    cx.notify();
                }
            }
            WorkspacesEvent::Retrying(key) => {
                if self.account.as_ref() == Some(key) {
                    self.phase = Phase::Starting;
                }
                cx.notify();
            }
            WorkspacesEvent::OpenLink(url) => {
                self.open_link_url(url.clone(), window, cx);
            }
        }
    }

    /// Titles the window after the workspace it shows: what the Window menu,
    /// the Dock and the taskbar list it as.
    fn sync_title(&self, window: &mut Window, cx: &App) {
        let w = self.workspaces.read(cx);
        let title = w
            .shown_in(self.window_id)
            .and_then(|k| w.display_name(k, cx))
            .unwrap_or_else(|| crate::menus::APP_NAME.into());
        if window.window_title() != title.as_ref() {
            window.set_window_title(&title);
        }
    }

    /// Makes the view show the session of its window's workspace.
    fn sync_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.observe_background(cx);
        self.sync_title(window, cx);
        self.carry_drafts(cx);
        let renewed = self.drop_gone_panes(window, cx);
        self.apply_restores(window, cx);
        self.fill_waiting_panes(window, cx);
        let id = self.window_id;
        let opening = self.workspaces.update(cx, |w, _| w.take_opening(id));
        let (active, session) = {
            let w = self.workspaces.read(cx);
            (
                w.shown_in(self.window_id).cloned(),
                w.session_in(self.window_id),
            )
        };
        match (active, session) {
            (None, _) => {
                if self.ready.is_some() || self.phase != Phase::NoAccounts {
                    self.collapse_panes(window, cx);
                    self.ready = None;
                    self.in_pane(cx, |p, _| p.clear());
                    self.account = None;
                    self.phase = Phase::NoAccounts;
                    if self.sign_in.is_none() {
                        self.show_sign_in(true, window, cx);
                    }
                }
            }
            (Some(key), Some(session)) => {
                self.account = Some(key);
                if self.ready.as_ref().is_none_or(|r| r.session != session) {
                    // Another pane that shows what was asked for takes the
                    // focus and every pane stays as it is.
                    let selected = session.read(cx).selected().cloned();
                    let shown = match opening {
                        // Signed in to again: the focused pane keeps the focus.
                        Opening::Workspace if self.renews_shown(&session, cx) => None,
                        // An empty pane of it, only when it was signed in to again.
                        Opening::Workspace => {
                            self.pane_showing_workspace(&session, cx).or_else(|| {
                                (renewed.into_iter()).find(|id| {
                                    self.pane_session(*id, cx).as_ref() == Some(&session)
                                })
                            })
                        }
                        Opening::Conversation => {
                            selected.and_then(|c| self.pane_showing(&session, &c, cx))
                        }
                        Opening::Screen => None,
                    };
                    match shown {
                        Some(id) if opening == Opening::Conversation => {
                            self.focus_opened(id, window, cx)
                        }
                        Some(id) => {
                            self.focus_split(id, window, cx);
                            self.focus_shown(window, cx);
                        }
                        None => self.show_session(session, window, cx),
                    }
                }
            }
            (Some(key), None) => {
                let phase = self.start_phase(&key, cx);
                let left = self.ready.is_some();
                let switched = self.account.as_ref() != Some(&key);
                if self.shown(cx).waiting.as_ref() == Some(&key) {
                    // The focused pane shows it already.
                } else if let Some(id) = self.pane_waiting(&key, cx) {
                    self.focus_split(id, window, cx);
                    self.focus_shown(window, cx);
                } else {
                    // Only the focused pane changes: the others keep theirs.
                    self.leave_session(cx);
                    self.ready = None;
                    self.in_pane(cx, |p, _| p.wait_for(key.clone()));
                    if self.is_split() {
                        self.hold_panes(None, window, cx);
                        self.focus_shown(window, cx);
                    }
                }
                self.account = Some(key);
                // Its start may have ended before this window showed it:
                // nothing else will say so.
                if phase != Phase::Starting || left || switched {
                    self.phase = phase;
                }
            }
        }
        // The focused pane may have just taken its session.
        self.apply_restores(window, cx);
        cx.notify();
    }

    /// Watches every workspace but the active one (which the view observes
    /// already) for badge changes.
    fn observe_background(&mut self, cx: &mut Context<Self>) {
        self.rail_subs.clear();
        let (active, sessions): (Option<WorkspaceKey>, Vec<_>) = {
            let w = self.workspaces.read(cx);
            (
                w.shown_in(self.window_id).cloned(),
                w.accounts()
                    .iter()
                    .filter_map(|a| w.session(&a.key).map(|s| (a.key.clone(), s)))
                    .collect(),
            )
        };
        for (key, session) in sessions {
            if active.as_ref() == Some(&key) {
                continue;
            }
            let sub = cx.observe(&session, move |this, session, cx| {
                let synced = session.read(cx).synced();
                let s = session.read(cx).state();
                let t = s.totals();
                let marks = (
                    t.mentions,
                    t.conversations > 0,
                    s.session == Session::Expired,
                    s.lean,
                    s.self_user
                        .as_ref()
                        .and_then(|me| s.dnd.get(me))
                        .is_some_and(|d| d.active(components::now_secs(cx))),
                    // The rail takes its baseline when the sync ends.
                    synced,
                );
                if this.rail_marks.insert(key.clone(), marks) != Some(marks) {
                    cx.notify();
                }
            });
            self.rail_subs.push(sub);
        }
    }

    /// The signed-in user of the shown workspace, for the bottom of the rail:
    /// a click opens the own profile (status and presence). Rebuilt only when
    /// the session, the name or the presence changes.
    fn rail_self(&mut self, cx: &App) -> Option<components::rail::RailSelf> {
        let session = self.ready.as_ref()?.session.clone();
        let state = session.read(cx).state();
        let me = state.self_user.as_ref()?;
        let name = state
            .members
            .get(me)
            .and_then(components::sidebar::best_name)
            .or_else(|| {
                state
                    .profiles
                    .get(me)
                    .map(|p| p.display_name.clone())
                    .filter(|n| !n.is_empty())
            })?;
        let active = state.presence.get(me).copied().or(state
            .presence_setting
            .map(|p| p == domain::PresenceSetting::Auto));
        let avatar = state.members.get(me).and_then(|m| {
            m.avatar_for(themes::metrics::LAYOUT_MSG_AVATAR.as_f32())
                .cloned()
        });
        let id = session.entity_id();
        if let Some(c) = self.rail_self.as_ref().filter(|c| {
            c.session == id && c.name == name && c.active == active && c.avatar == avatar
        }) {
            return Some(c.item.clone());
        }
        let me = me.clone();
        let item = components::rail::RailSelf::new(
            name.clone().into(),
            active,
            std::rc::Rc::new(move |_, cx| {
                let me = me.clone();
                session.update(cx, |s, cx| {
                    components::TimelineSource::open_profile(s, me, cx)
                });
            }),
        )
        .with_avatar(avatar.clone());
        self.rail_self = Some(RailSelfCache {
            session: id,
            name,
            active,
            avatar,
            item: item.clone(),
        });
        Some(item)
    }

    /// What the titlebar's buttons do and say. The callbacks are built once
    /// (they hold the root weakly, so there is no cycle) and the labels once
    /// per language and workspace name, so a redraw allocates none of them;
    /// only the flags are read on every call.
    pub fn titlebar_actions(&mut self, cx: &mut Context<Self>) -> titlebar::BarActions {
        let l = i18n::gpui::localizer(cx);
        let session = self.ready.as_ref().map(|r| r.session.read(cx));
        let workspace = session.map(|s| &s.state().name).filter(|n| !n.is_empty());
        // The bell is crossed out while notifications are paused.
        let paused = session.is_some_and(|s| s.notifications_paused(components::now_secs(cx)));
        let me = cx.entity().downgrade();
        let cache = self.titlebar_cache.get_or_insert_with(|| {
            let (back, forward, search, pause) = (me.clone(), me.clone(), me.clone(), me);
            let label = gpui::SharedString::default;
            TitlebarCache {
                labelled: None,
                actions: titlebar::BarActions {
                    back: Rc::new(move |_, window, cx| {
                        back.update(cx, |this, cx| this.go_back(window, cx)).ok();
                    }),
                    forward: Rc::new(move |_, window, cx| {
                        forward
                            .update(cx, |this, cx| this.go_forward(window, cx))
                            .ok();
                    }),
                    search: Rc::new(move |_, window, cx| {
                        search
                            .update(cx, |this, cx| this.open_quick_switcher(window, cx))
                            .ok();
                    }),
                    pause: Rc::new(move |_, window, cx| {
                        pause
                            .update(cx, |this, cx| {
                                this.press_menu_button(
                                    MenuButton::Pause,
                                    window,
                                    cx,
                                    |this, w, cx| this.pause_notifications(w, cx),
                                )
                            })
                            .ok();
                    }),
                    help: Rc::new(move |_, _, cx| cx.open_url(crate::menus::DOCS_URL)),
                    can_back: false,
                    can_forward: false,
                    paused: false,
                    search_label: label(),
                    back_label: label(),
                    forward_label: label(),
                    pause_label: label(),
                    help_label: label(),
                    search_key: titlebar::search_key(cx),
                },
            }
        });
        let fresh = cache
            .labelled
            .as_ref()
            .is_some_and(|(with, name)| Arc::ptr_eq(with, &l) && name.as_ref() == workspace);
        if !fresh {
            let a = &mut cache.actions;
            a.search_label = match workspace {
                Some(name) => t!(l, "titlebar-search", workspace = name.to_string()).into_owned(),
                None => t!(l, "titlebar-search-plain").into_owned(),
            }
            .into();
            a.back_label = t!(l, "titlebar-back").into_owned().into();
            a.forward_label = t!(l, "titlebar-forward").into_owned().into();
            a.pause_label = t!(l, "action-workspace-pause-notifications")
                .into_owned()
                .into();
            a.help_label = t!(l, "titlebar-help").into_owned().into();
            a.search_key = titlebar::search_key(cx);
            cache.labelled = Some((l, workspace.cloned()));
        }
        let mut actions = cache.actions.clone();
        (actions.can_back, actions.can_forward) = self.nav_enabled(cx);
        actions.paused = paused;
        actions
    }

    /// The rail's entries from the manager's accounts and sessions.
    fn rail_items(&mut self, cx: &App) -> Vec<RailItem> {
        let generation = cx.try_global::<SettingsStore>().map(|s| s.generation());
        let w = self.workspaces.read(cx);
        // Borrowed, and copied only to change them: the rail is built on every frame.
        let mut accounts = Cow::Borrowed(w.accounts());
        let active = w.shown_in(self.window_id);
        // The active workspace's icon is the freshly read account row's.
        if let Some(icon) = &self.rail_icon
            && let Some(at) = accounts
                .iter()
                .position(|a| Some(&a.key) == active && a.icon.as_ref() != Some(icon))
        {
            accounts.to_mut()[at].icon = Some(icon.clone());
        }
        let stale = self.rail_accents.as_ref().is_none_or(|(g, m)| {
            Some(*g) != generation || accounts.iter().any(|a| !m.contains_key(&a.key))
        });
        if stale {
            let map = cx
                .try_global::<SettingsStore>()
                .map(|store| {
                    accounts
                        .iter()
                        .map(|a| {
                            let accent = store
                                .for_workspace(&a.key)
                                .accent
                                .as_deref()
                                .and_then(components::rail::parse_accent);
                            (a.key.clone(), accent)
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.rail_accents = Some((generation.unwrap_or(0), map));
        }
        let accents = self.rail_accents.as_ref().map(|(_, m)| m);
        let states: Vec<_> = accounts
            .iter()
            .filter_map(|a| {
                w.session(&a.key)
                    .map(|s| (a.key.clone(), s.read(cx).state()))
            })
            .collect();
        let mut items = components::rail::rail_items(
            &accounts,
            &states,
            active,
            &|k| accents.and_then(|m| m.get(k).copied().flatten()),
            components::now_secs(cx),
        );
        let id = self.window_id;
        components::rail::mark_windows(
            &mut items,
            &|k| w.shown_elsewhere(k, id),
            w.main_windows() > 1,
        );
        items
    }

    /// `workspace::ActivateWorkspace1` .. `9`, `NextWorkspace`, `PreviousWorkspace`.
    fn switch_workspace(&mut self, target: Option<WorkspaceKey>, cx: &mut Context<Self>) {
        if let Some(key) = target {
            let id = self.window_id;
            self.workspaces
                .update(cx, |w, cx| w.activate_in(Some(id), &key, cx));
        }
    }

    /// The other main window that shows `ws`, when this one does not: work
    /// on `ws` goes there.
    fn window_for(&self, ws: &WorkspaceKey, cx: &App) -> Option<gpui::WindowHandle<RootView>> {
        let w = self.workspaces.read(cx);
        if w.shown_in(self.window_id) == Some(ws) || !w.shown_elsewhere(ws, self.window_id) {
            return None;
        }
        w.window_showing(ws)?.downcast::<RootView>()
    }

    /// Runs `f` on main window `handle`'s view once this update is done, and
    /// brings that window forward.
    fn forward(
        handle: gpui::WindowHandle<RootView>,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut RootView, &mut Window, &mut Context<RootView>) + 'static,
    ) {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |root, window, cx| {
                window.activate_window();
                f(root, window, cx);
            });
        });
    }

    /// Shows `ws` in this window (it is not open in another one) for what
    /// `opening` says.
    fn show_here(&mut self, ws: &WorkspaceKey, opening: Opening, cx: &mut Context<Self>) {
        let id = self.window_id;
        self.workspaces
            .update(cx, |w, cx| w.activate_for(Some(id), ws, opening, cx));
    }

    /// Starts `ws` (a new sign-in or a re-sign-in) and makes it the active one.
    fn start_account(&mut self, ws: WorkspaceKey, cx: &mut Context<Self>) {
        // A successful sign-in releases the expiry latch, so a later expiry of
        // this workspace may notify again.
        if let Some(hub) = cx
            .try_global::<crate::notifications::Notifications>()
            .cloned()
        {
            hub.signed_in(&ws, cx);
        }
        self.account = Some(ws.clone());
        self.phase = Phase::Starting;
        self.workspaces.update(cx, |w, cx| w.adopt(ws, cx));
        cx.notify();
    }

    /// Starts the workspaces a sign-in saved. The last one started is shown:
    /// `reauth`, the workspace the user signed in to again, when it is there.
    fn start_accounts(
        &mut self,
        mut keys: Vec<WorkspaceKey>,
        reauth: Option<&WorkspaceKey>,
        cx: &mut Context<Self>,
    ) {
        keys.sort_by_key(|k| Some(k) == reauth);
        for ws in keys {
            self.start_account(ws, cx);
        }
    }

    /// The error shown in the window, if any.
    pub fn error_banner(&self, cx: &App) -> Option<String> {
        match (&self.phase, &self.ready) {
            (Phase::Failed(msg), _) => Some(i18n::gpui::localizer(cx).text(msg).into_owned()),
            (Phase::Ready, Some(r)) => r
                .session
                .read(cx)
                .bootstrap_error()
                .map(|e| load_failed_text(cx, e)),
            _ => None,
        }
    }

    /// Whether the window shows "Still connecting" (the first bootstrap has
    /// not answered yet and no error is shown).
    pub fn connecting(&self, cx: &App) -> bool {
        match (&self.phase, &self.ready) {
            (Phase::Ready, Some(r)) => r.session.read(cx).connecting(),
            _ => false,
        }
    }

    /// The open sign-in screen, if any.
    pub fn sign_in_screen(&self) -> Option<&Entity<SignInScreen>> {
        self.sign_in
            .as_ref()
            .map(|(s, _)| s)
            .or(self.sign_in_window.as_ref().map(|w| &w.screen))
    }

    /// The name the expiry banner uses for the active workspace.
    fn expired_workspace_name(&self, ws: Option<&WorkspaceKey>, cx: &App) -> String {
        match ws {
            Some(ws) => crate::notifications::Notifications::expired_notice(ws, "", cx)
                .workspace_name
                .to_string(),
            None => String::new(),
        }
    }

    /// Whether the "offline" banner is shown.
    pub fn offline_banner_visible(&self, cx: &App) -> bool {
        match (&self.phase, &self.ready) {
            (Phase::Ready, Some(r)) => {
                let s = r.session.read(cx).state();
                // A failed bootstrap has its own strip with Retry; "Retry now"
                // only reconnects an established session.
                s.session != Session::Expired
                    && s.connection == domain::Connection::Offline
                    && r.session.read(cx).bootstrap_error().is_none()
            }
            _ => false,
        }
    }

    /// Whether the "session ends soon" banner is shown.
    pub fn expiring_banner_visible(&self, cx: &App) -> bool {
        match (&self.phase, &self.ready) {
            (Phase::Ready, Some(r)) => {
                let s = r.session.read(cx);
                s.state().session == Session::Valid && s.session_expiring_soon(cx)
            }
            _ => false,
        }
    }

    /// Whether the "session expired" banner is shown.
    pub fn expiry_banner_visible(&self, cx: &App) -> bool {
        match (&self.phase, &self.ready) {
            (Phase::Expired, _) => true,
            (Phase::Ready, Some(r)) => r.session.read(cx).state().session == Session::Expired,
            _ => false,
        }
    }

    /// Shows the sign-in in the main window; with `welcome`, behind the
    /// first-run Welcome and provider screens.
    fn show_sign_in(&mut self, welcome: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(signin) = self.registry.sign_in() else {
            return;
        };
        let (screen, sub) = self.main_sign_in(signin, cx);
        let focus = screen.read(cx).focus_handle(cx);
        self.sign_in = Some((screen.clone(), sub));
        self.end_onboarding();
        if welcome {
            let providers = self
                .registry
                .sign_ins()
                .iter()
                .map(|s| ProviderCard {
                    name: s.provider_name(),
                    description: s.provider_description(),
                    capabilities: s.provider_capabilities(),
                    logo: s.provider_logo(),
                })
                .collect();
            let ob = cx.new(|cx| Onboarding::new(providers, screen, cx));
            if let Some(store) = cx.try_global::<SettingsStore>() {
                let locale = store.current().locale.clone();
                ob.update(cx, |o, cx| o.set_language(locale, cx));
            }
            let sub =
                cx.subscribe_in(
                    &ob,
                    window,
                    |this, _, ev: &OnboardingEvent, window, cx| match ev {
                        OnboardingEvent::ProviderChosen(i) => this.choose_provider(*i, cx),
                        OnboardingEvent::Finished => this.finish_onboarding(window, cx),
                        OnboardingEvent::LanguageChosen(l) => Self::write_locale(l.clone(), cx),
                        OnboardingEvent::Dismissed => {}
                    },
                );
            window.focus(&ob.read(cx).focus_handle_for(cx), cx);
            self.onboarding = Some((ob, sub));
        } else {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Writes the `locale` setting; the settings store applies it live.
    fn write_locale(locale: settings::LocaleSetting, cx: &mut Context<Self>) {
        let path = crate::app_state::settings_path(cx);
        if let Err(e) = crate::settings_window::GeneralChange::Locale(locale).write(&path) {
            crate::log::error(&format!("settings: cannot write the language: {e}"));
        }
    }

    /// The provider picker moved on: with more than one provider, the sign-in
    /// step shows the chosen provider's screen.
    fn choose_provider(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.registry.sign_ins().len() < 2 {
            return;
        }
        let Some(signin) = self.registry.sign_ins().get(index).cloned() else {
            return;
        };
        let (screen, sub) = self.main_sign_in(signin, cx);
        if let Some((ob, _)) = &self.onboarding {
            ob.update(cx, |o, cx| o.set_sign_in(screen.clone(), cx));
        }
        self.sign_in = Some((screen, sub));
    }

    /// A sign-in screen for the main window and what its events do.
    fn main_sign_in(
        &mut self,
        signin: Rc<dyn components::sign_in::SignIn>,
        cx: &mut Context<Self>,
    ) -> (Entity<SignInScreen>, Subscription) {
        signin.set_top_inset(f32::from(titlebar::top_inset()));
        let screen = cx.new(|cx| SignInScreen::new(signin, cx));
        let sub = cx.subscribe(&screen, |this, _, ev: &SignInEvent, cx| {
            match ev {
                SignInEvent::SignedIn(ws) => {
                    this.sign_in = None;
                    this.start_account(ws.clone(), cx);
                    this.begin_first_sync(vec![ws.clone()], cx);
                }
                SignInEvent::Added(keys) => {
                    this.sign_in = None;
                    for ws in keys {
                        this.start_account(ws.clone(), cx);
                    }
                    this.begin_first_sync(keys.clone(), cx);
                }
                SignInEvent::Cancelled => {
                    // Keep the signed-out screen; close it over an existing account.
                    if this.account.is_some() {
                        this.sign_in = None;
                    }
                }
            }
            cx.notify();
        });
        (screen, sub)
    }

    /// The first-run screens, while they show (Welcome to first sync).
    pub fn onboarding(&self) -> Option<&Entity<Onboarding>> {
        self.onboarding.as_ref().map(|(o, _)| o)
    }

    /// The Welcome and provider screens of the add-workspace window, while it
    /// shows them.
    pub fn sign_in_window_onboarding(&self) -> Option<&Entity<Onboarding>> {
        self.sign_in_window
            .as_ref()
            .and_then(|w| w.onboarding.as_ref())
    }

    /// The first-run tour, while it shows.
    pub fn tour(&self) -> Option<&Entity<Tour>> {
        self.tour.as_ref().map(|(t, _)| t)
    }

    /// The first-run sign-in added `keys`: the first-sync screen follows them.
    fn begin_first_sync(&mut self, keys: Vec<WorkspaceKey>, cx: &mut Context<Self>) {
        let Some((ob, _)) = &self.onboarding else {
            return;
        };
        let rows = keys
            .iter()
            .map(|k| WorkspaceSync {
                key: k.to_string(),
                name: self.workspace_name(k, cx),
                progress: SyncProgress::default(),
            })
            .collect();
        ob.update(cx, |o, cx| o.start_first_sync(rows, cx));
        self.first_sync = keys;
        self.first_sync_failed.clear();
        self.watch_first_sync(cx);
    }

    /// The name of `key` from its session, its account row or its id.
    fn workspace_name(&self, key: &WorkspaceKey, cx: &App) -> String {
        let w = self.workspaces.read(cx);
        w.session(key)
            .map(|s| s.read(cx).state().name.to_string())
            .filter(|n| !n.is_empty())
            .or_else(|| {
                w.accounts()
                    .iter()
                    .find(|a| &a.key == key)
                    .map(|a| a.name.to_string())
                    .filter(|n| !n.is_empty())
            })
            .unwrap_or_else(|| key.id.0.clone())
    }

    /// Follows the progress events of the first-sync workspaces' sessions
    /// (no timer: each session says when its sync moved).
    fn watch_first_sync(&mut self, cx: &mut Context<Self>) {
        let sessions: Vec<_> = {
            let w = self.workspaces.read(cx);
            self.first_sync
                .iter()
                .filter_map(|k| w.session(k))
                .collect()
        };
        self.first_sync_subs = sessions
            .iter()
            .map(|s| {
                cx.subscribe(s, |this, _, ev: &SessionEvent, cx| {
                    if matches!(ev, SessionEvent::SyncProgress | SessionEvent::Conversations) {
                        this.refresh_first_sync(cx);
                    }
                })
            })
            .collect();
        self.refresh_first_sync(cx);
    }

    /// Hands the first-sync screen every workspace's latest progress.
    fn refresh_first_sync(&mut self, cx: &mut Context<Self>) {
        let Some((ob, _)) = &self.onboarding else {
            return;
        };
        let list: Vec<WorkspaceSync> = self
            .first_sync
            .iter()
            .map(|k| {
                let progress = match self.workspaces.read(cx).session(k) {
                    Some(s) => s.read(cx).sync_progress().clone(),
                    None => SyncProgress {
                        failed: self.first_sync_failed.contains(k),
                        ..Default::default()
                    },
                };
                WorkspaceSync {
                    key: k.to_string(),
                    name: self.workspace_name(k, cx),
                    progress,
                }
            })
            .collect();
        ob.update(cx, |o, cx| o.set_sync(list, cx));
    }

    /// Drops the first-run screens and everything the first sync followed, so
    /// a later workspace event neither moves the focus nor watches old sessions.
    fn end_onboarding(&mut self) {
        self.onboarding = None;
        self.first_sync.clear();
        self.first_sync_failed.clear();
        self.first_sync_subs.clear();
    }

    /// Workspaces the first-sync screen still follows (tests).
    pub fn first_sync_pending(&self) -> usize {
        self.first_sync.len()
    }

    /// "Open Parla" after the first sync: the main window, then the tour the
    /// first time.
    fn finish_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_onboarding();
        if crate::tour_state::dismissed(cx) {
            self.focus_chat_or_root(window, cx);
        } else {
            self.show_tour(window, cx);
        }
        cx.notify();
    }

    fn show_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mac = cfg!(target_os = "macos");
        let rows = crate::shortcuts::current(cx);
        let keys_for = |action: &str| {
            rows.iter()
                .find(|r| r.action == action)
                .and_then(|r| r.keystrokes.clone())
                .map(|k| crate::shortcuts::key_caps(&k, mac).join(if mac { "" } else { "+" }))
                .unwrap_or_default()
        };
        let keys = TourKeys {
            workspace_first: keys_for("workspace::ActivateWorkspace1"),
            workspace_last: keys_for("workspace::ActivateWorkspace9"),
            switcher: keys_for("workspace::QuickSwitch"),
            shortcuts: keys_for("app::OpenKeyboardShortcuts"),
        };
        // The tour points at the sidebar: open it first.
        if self.committed_sidebar(cx).collapsed() {
            self.toggle_sidebar(cx);
        }
        let layout = TourLayout {
            top: if mac {
                themes::metrics::layout_titlebar()
            } else {
                themes::metrics::SPACE_0
            },
            rail: themes::metrics::layout_rail(),
            sidebar: self
                .committed_sidebar(cx)
                .shown(window.viewport_size().width, self.sidebar_reserved(cx)),
        };
        let targets = self.tour_targets.clone();
        // The rail measures its "+" tile through the global.
        cx.set_global(targets.clone());
        let tour = cx.new(|cx| {
            Tour::new(layout, cx)
                .with_keys(keys)
                .with_targets(targets, cx)
        });
        let sub = cx.subscribe_in(&tour, window, |this, _, ev: &TourEvent, window, cx| {
            match ev {
                TourEvent::Dismissed => {
                    this.tour = None;
                    this.tour_targets.clear();
                    crate::tour_state::dismiss(cx);
                    this.focus_chat_or_root(window, cx);
                }
            }
            cx.notify();
        });
        window.focus(&tour.read(cx).focus_handle_for(), cx);
        self.tour = Some((tour, sub));
    }

    /// Rail "add workspace": its own window starts at the first-run Welcome
    /// and provider screens; an open one is brought to the front. With no
    /// account the main window shows them.
    pub fn add_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sign_in.is_some() {
            return;
        }
        if self.ready.is_none() && self.account.is_none() {
            self.show_sign_in(true, window, cx);
            return;
        }
        self.open_sign_in_window(true, None, cx);
    }

    /// `auth::SignInAgain`: opens the sign-in screen for the expired account,
    /// without the Welcome (the provider is known).
    pub fn sign_in_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sign_in_again_to(self.account.clone(), window, cx);
    }

    /// [`Self::sign_in_again`] for the workspace of one pane.
    fn sign_in_again_to(
        &mut self,
        ws: Option<WorkspaceKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sign_in.is_some() {
            return;
        }
        if self.ready.is_none() && ws.is_none() {
            self.show_sign_in(true, window, cx);
            return;
        }
        self.open_sign_in_window(false, ws, cx);
    }

    /// A click on an expired-session notification: bring the workspace whose
    /// session ended forward, then open the same sign-in window the banner's
    /// "Sign in again" button uses.
    pub fn sign_in_again_for(&mut self, ws: &WorkspaceKey, cx: &mut Context<Self>) {
        self.workspaces.update(cx, |w, cx| w.activate(ws, cx));
        self.open_sign_in_window(false, Some(ws.clone()), cx);
    }

    /// What a sign-in screen of the add-workspace window does when it ends.
    fn watch_window_screen(
        &mut self,
        screen: &Entity<SignInScreen>,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe(screen, |this, screen, ev: &SignInEvent, cx| {
            match ev {
                SignInEvent::SignedIn(ws) => this.start_account(ws.clone(), cx),
                SignInEvent::Added(keys) => {
                    let reauth = screen.read(cx).reauth().cloned();
                    this.start_accounts(keys.clone(), reauth.as_ref(), cx);
                }
                SignInEvent::Cancelled => {}
            }
            this.close_sign_in_window(cx);
        })
    }

    /// The window's provider picker chose a provider: its sign-in screen
    /// replaces the shown one.
    fn choose_window_provider(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.registry.sign_ins().len() < 2 {
            return;
        }
        let Some(signin) = self.registry.sign_ins().get(index).cloned() else {
            return;
        };
        signin.set_top_inset(f32::from(titlebar::top_inset()));
        let screen = cx.new(|cx| SignInScreen::new(signin, cx));
        let events = self.watch_window_screen(&screen, cx);
        let Some(open) = &mut self.sign_in_window else {
            return;
        };
        let handle = open.handle;
        if let Some(ob) = &open.onboarding {
            ob.update(cx, |o, cx| o.set_sign_in(screen.clone(), cx));
        }
        open.screen = screen.clone();
        open.events = events;
        // The window's own copy follows, so the dropped screen is freed, and
        // the new screen takes the focus.
        let _ = handle.update(cx, |w, window, cx| {
            w.set_screen(screen.clone());
            let focus = screen.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        });
    }

    /// Opens the add-workspace window, behind the Welcome and provider screens
    /// with `welcome`; an open one is brought to the front. No first sync or
    /// tour follows: the workspace joins the main window. `reauth` is the
    /// workspace to sign in to again, if it is not for a new one.
    fn open_sign_in_window(
        &mut self,
        welcome: bool,
        reauth: Option<WorkspaceKey>,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &self.sign_in_window {
            let _ = open
                .handle
                .update(cx, |_, window, _| window.activate_window());
            return;
        }
        if self.sign_in_window_opening {
            return;
        }
        let Some(signin) = self.registry.sign_in() else {
            return;
        };
        signin.set_top_inset(f32::from(titlebar::top_inset()));
        let providers: Vec<ProviderCard> = self
            .registry
            .sign_ins()
            .iter()
            .map(|s| ProviderCard {
                name: s.provider_name(),
                description: s.provider_description(),
                capabilities: s.provider_capabilities(),
                logo: s.provider_logo(),
            })
            .collect();
        self.sign_in_window_opening = true;
        let this = cx.weak_entity();
        crate::sign_in_window::open(
            cx,
            welcome,
            move |_window, cx| {
                let screen = cx.new(|cx| SignInScreen::new(signin, cx).for_reauth(reauth));
                let ob = welcome.then(|| {
                    let ob = cx.new(|cx| {
                        Onboarding::new(providers, screen.clone(), cx).for_added_workspace()
                    });
                    if let Some(store) = cx.try_global::<SettingsStore>() {
                        let locale = store.current().locale.clone();
                        ob.update(cx, |o, cx| o.set_language(locale, cx));
                    }
                    ob
                });
                (screen, ob)
            },
            move |handle, cx| {
                let _ = this.update(cx, |this, cx| this.sign_in_window_opened(handle, cx));
            },
        );
    }

    /// The sign-in window opened (`None`: it could not): keeps its state and
    /// follows its screen.
    fn sign_in_window_opened(
        &mut self,
        handle: Option<gpui::WindowHandle<crate::sign_in_window::SignInWindow>>,
        cx: &mut Context<Self>,
    ) {
        self.sign_in_window_opening = false;
        let Some(handle) = handle else {
            return;
        };
        let Ok(view) = handle.entity(cx) else {
            return;
        };
        let screen = view.read(cx).screen().clone();
        let onboarding = view.read(cx).onboarding().cloned();
        let events = self.watch_window_screen(&screen, cx);
        let mut subs = Vec::new();
        if let Some(ob) = &onboarding {
            subs.push(
                cx.subscribe(ob, |this, _, ev: &OnboardingEvent, cx| match ev {
                    OnboardingEvent::ProviderChosen(i) => this.choose_window_provider(*i, cx),
                    OnboardingEvent::LanguageChosen(l) => Self::write_locale(l.clone(), cx),
                    OnboardingEvent::Dismissed => {
                        if let Some(screen) = this.sign_in_window.as_ref().map(|w| w.screen.clone())
                        {
                            this.start_saved(&screen, cx);
                        }
                        this.close_sign_in_window(cx);
                    }
                    OnboardingEvent::Finished => {}
                }),
            );
        }
        // Closing the window by hand ends the flow too.
        subs.push(cx.observe_release(&view, |this, _, cx| {
            if let Some(open) = this.sign_in_window.take() {
                this.start_saved(&open.screen, cx);
            }
            cx.notify();
        }));
        self.sign_in_window = Some(SignInWindowState {
            handle,
            screen,
            onboarding,
            events,
            _subs: subs,
        });
        cx.activate(true);
    }

    /// Starts what `screen` saved before its flow was closed without an event.
    fn start_saved(&mut self, screen: &Entity<SignInScreen>, cx: &mut Context<Self>) {
        let (saved, reauth) = screen.update(cx, |s, cx| {
            (s.take_reported_refresh(cx), s.reauth().cloned())
        });
        self.start_accounts(saved, reauth.as_ref(), cx);
    }

    fn close_sign_in_window(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.sign_in_window.take() {
            let _ = open
                .handle
                .update(cx, |_, window, _| window.remove_window());
        }
        cx.notify();
    }

    /// `workspace::RemoveWorkspace`: after a confirmation naming the workspace,
    /// signs it out and deletes its local data (database, key, media cache).
    pub fn remove_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.account.clone() else {
            return;
        };
        self.remove_workspace_key(key, window, cx);
    }

    /// The same for a chosen workspace (the rail's context menu).
    fn remove_workspace_key(
        &mut self,
        key: WorkspaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::media_viewer::close(cx);
        crate::code_viewer::close(cx);
        crate::list_viewer::close(cx);
        crate::canvas_viewer::close(cx);
        let name = {
            let w = self.workspaces.read(cx);
            w.accounts()
                .iter()
                .find(|a| a.key == key)
                .map(|a| a.name.to_string())
                .unwrap_or_else(|| key.id.0.clone())
        };
        // What only this device holds; unknown until the session has read it.
        // Each draft counts once, stored or still only in a composer. A stored
        // draft whose composer was just emptied still counts.
        let session = self.workspaces.read(cx).session(&key);
        let unsent = session.and_then(|session| {
            let composing = self.composing_drafts(&session, window, cx);
            let s = session.read(cx);
            let (drafts, scheduled) = s.unsent_counts()?;
            let unsaved = composing.iter().filter(|k| s.draft(k).is_none()).count();
            Some((drafts + unsaved, scheduled))
        });
        let l = i18n::gpui::localizer(cx);
        let drafts_row = match unsent {
            Some((drafts, scheduled)) => t!(
                l,
                "shell-remove-item-drafts-counted",
                drafts = drafts,
                scheduled = scheduled
            ),
            None => t!(l, "shell-remove-item-drafts"),
        };
        let (title, detail, confirm) = (
            t!(l, "shell-remove-title", name = name.clone()).into_owned(),
            t!(l, "shell-remove-detail").into_owned(),
            t!(l, "shell-remove-confirm").into_owned(),
        );
        let icon = Some(components::icon::IconName::Trash);
        // The board's remove confirm: what goes, and the name typed first.
        let list = app_confirm::Extras {
            checklist: [
                t!(l, "shell-remove-item-messages"),
                drafts_row,
                t!(l, "shell-remove-item-sign-in"),
            ]
            .into_iter()
            .map(|t| components::ChecklistRow::fixed(t.into_owned()))
            .collect(),
            typed: Some(name),
            ..Default::default()
        };
        self.confirm(
            title,
            detail,
            confirm,
            icon,
            list,
            window,
            cx,
            move |this, cx| {
                let task = this.workspaces.update(cx, |w, cx| w.remove(&key, cx));
                this.finish_removal(task, cx);
            },
        );
    }

    /// `app::DeleteAllData`: after the "Remove all local data?" confirmation,
    /// removes every workspace, the app store, the plugins and the data and
    /// cache dirs (and the settings, keymap and themes when that row is
    /// ticked), then quits.
    pub fn delete_all_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspaces = self.workspaces.read(cx).accounts().len();
        let l = i18n::gpui::localizer(cx);
        app_confirm::open(
            self,
            t!(l, "shell-delete-all-title").into_owned(),
            String::new(),
            t!(l, "shell-delete-all-confirm").into_owned(),
            true,
            Some(components::icon::IconName::Refresh),
            delete_all_extras(&l, workspaces),
            window,
            cx,
            |this, ticked, _window, cx| this.delete_all_now(delete_all_settings(ticked), cx),
        );
    }

    /// The removal itself, for a caller that already asked (the Settings
    /// window's danger zone): `settings` also deletes the settings, keymap and
    /// themes. Quits once everything is gone; a failure shows a notice instead.
    pub fn delete_all_now(&mut self, settings: bool, cx: &mut Context<Self>) {
        let task = self
            .workspaces
            .update(cx, |w, cx| w.delete_all_with(settings, cx));
        self.finish_removal_then(task, true, cx);
    }

    /// Asks `title` with Cancel (the default) and `confirm`; runs `then` only
    /// on `confirm`. Every caller is a step that cannot be undone, so the
    /// confirm button is filled in the danger colour.
    #[allow(clippy::too_many_arguments)]
    fn confirm(
        &mut self,
        title: String,
        detail: String,
        confirm: String,
        icon: Option<components::icon::IconName>,
        extras: app_confirm::Extras,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        app_confirm::open(
            self,
            title,
            detail,
            confirm,
            true,
            icon,
            extras,
            window,
            cx,
            move |this, _ticked, _window, cx| then(this, cx),
        );
    }

    /// Shows a removal that failed part way (it is safe to run again).
    fn finish_removal(
        &mut self,
        task: Task<Result<(), crate::providers::RemoveError>>,
        cx: &mut Context<Self>,
    ) {
        self.finish_removal_then(task, false, cx);
    }

    /// [`Self::finish_removal`]; with `quit`, a removal that succeeded quits
    /// the app.
    fn finish_removal_then(
        &mut self,
        task: Task<Result<(), crate::providers::RemoveError>>,
        quit: bool,
        cx: &mut Context<Self>,
    ) {
        components::Toasts::remove(cx, "shell-removal-failed");
        cx.spawn(async move |this, cx| {
            let result = task.await;
            if quit && result.is_ok() {
                cx.update(crate::removal::quit);
                return;
            }
            this.update(cx, |_, cx| {
                if let Err(e) = result {
                    let text = match &e {
                        crate::providers::RemoveError::Running => {
                            i18n::LocalizedText::new("parla", "error-removal-running")
                        }
                        crate::providers::RemoveError::Provider(pe) => {
                            crate::error_text::provider_error(pe)
                        }
                    };
                    crate::log::error("removal failed");
                    let l = i18n::gpui::localizer(cx);
                    let why = l.text(&text).into_owned();
                    let said = t!(l, "shell-removal-failed", reason = why).into_owned();
                    say_failed("shell-removal-failed", said, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `auth::SignOut`: deletes the stored secrets and account, then shows sign-in.
    pub fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.account.clone() else {
            return;
        };
        self.sign_out_key(ws, window, cx);
    }

    /// Signs `ws` out, the shown workspace or not (the Settings window's
    /// workspace list, after its own confirmation).
    pub fn sign_out_key(&mut self, ws: WorkspaceKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(signin) = self.registry.sign_in() else {
            return;
        };
        crate::media_viewer::close(cx);
        crate::code_viewer::close(cx);
        crate::list_viewer::close(cx);
        crate::canvas_viewer::close(cx);
        let task = signin.sign_out(&ws);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, _window, cx| match result {
                Ok(()) => {
                    // The manager drops the session and shows the next account,
                    // or the sign-in screen when none is left.
                    this.workspaces.update(cx, |w, cx| w.forget(&ws, cx));
                }
                Err(e) => {
                    this.phase = Phase::Failed(
                        i18n::LocalizedText::new("i18n", "provider-error-detail").with("detail", e),
                    );
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The workspace icon the rail shows (the persisted account row's).
    pub fn rail_icon(&self) -> Option<&domain::ImageRef> {
        self.rail_icon.as_ref()
    }

    pub fn sidebar(&self) -> Option<&Entity<Sidebar<WorkspaceSession>>> {
        self.ready.as_ref().map(|r| &r.sidebar)
    }

    /// The rail badges that are moving (a test hook).
    #[doc(hidden)]
    pub fn rail_motion(&self) -> &components::badge_motion::RailMotion {
        &self.rail_motion
    }

    pub fn session(&self) -> Option<&Entity<WorkspaceSession>> {
        self.ready.as_ref().map(|r| &r.session)
    }

    /// The pane the keyboard works on.
    fn pane(&self) -> &Entity<PaneView> {
        &self.panes[&self.tree.focused()]
    }

    /// What the focused pane shows.
    fn shown<'a>(&self, cx: &'a App) -> &'a PaneView {
        self.pane().read(cx)
    }

    /// Changes what the focused pane shows. The root draws it: a caller that
    /// changes something visible notifies the root.
    fn in_pane<R>(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut PaneView, &mut Context<PaneView>) -> R,
    ) -> R {
        self.pane().clone().update(cx, f)
    }

    /// Empties the focused pane's right column ([`PaneView::close_right`]).
    fn close_right(&self, cx: &mut Context<Self>) {
        self.in_pane(cx, |p, cx| p.close_right(cx));
        // A split window's panes do not slide their panels.
        if self.is_split() {
            self.release_leaving(cx);
        }
    }

    /// Lets go of what the focused pane's closed panels held
    /// ([`PaneView::release_leaving`]).
    fn release_leaving(&self, cx: &mut Context<Self>) {
        self.in_pane(cx, |p, cx| p.release_leaving(cx));
    }

    /// Opens a centre view ([`PaneView::prepare_centre_view`]).
    fn prepare_centre_view(&self, cx: &mut Context<Self>) {
        self.in_pane(cx, |p, cx| p.prepare_centre_view(cx));
        if self.is_split() {
            self.release_leaving(cx);
        }
    }

    /// Replaces the focused pane's centre view. Every write of `collection`
    /// goes through here: the People directory stops watching its cards when
    /// it leaves, and the sidebar learns which row is open.
    fn set_collection(&self, view: Option<CollectionPane>, cx: &mut Context<Self>) {
        let Some(ready) = &self.ready else {
            return;
        };
        self.in_pane(cx, |p, cx| {
            replace_collection(&mut p.collection, &ready.session, &ready.sidebar, view, cx);
            match (&p.content, p.collection.is_some()) {
                (PaneContent::Empty { opens, .. }, true) => {
                    p.content = PaneContent::Screen { opens: *opens };
                }
                (PaneContent::Screen { opens }, false) => {
                    // A thread beside the screen stays, with no conversation
                    // of its own: a thread pane.
                    p.content = match &p.right {
                        Some(RightPanel::Thread(t)) if p.chat.is_none() => PaneContent::Thread {
                            opens: *opens,
                            root: t.panel.read(cx).root().clone(),
                        },
                        _ => PaneContent::empty(*opens),
                    };
                }
                (PaneContent::Thread { opens, .. }, true) => {
                    p.content = PaneContent::Screen { opens: *opens };
                }
                _ => {}
            }
        });
    }

    /// The conversation the timeline currently shows.
    pub fn shown_conversation<'a>(&self, cx: &'a App) -> Option<&'a ConversationId> {
        self.shown(cx).chat.as_ref().map(|c| &c.conversation)
    }

    /// The conversation on screen and its newest message, for the perf driver.
    #[cfg(feature = "fixture")]
    fn perf_shown(&self, cx: &App) -> crate::perf::presented::Shown {
        let id = self.shown_conversation(cx)?;
        let session = self.session()?.read_untracked(cx);
        let newest = session.state().windows.get(id)?.newest_ts()?;
        Some((id.clone(), newest.clone()))
    }

    /// The sidebar of `session`, kept while a pane shows it.
    fn sidebar_of(
        &mut self,
        session: &Entity<WorkspaceSession>,
        cx: &mut Context<Self>,
    ) -> Entity<Sidebar<WorkspaceSession>> {
        let shown = self.pane_sessions(cx);
        self.sidebars
            .retain(|id, _| shown.iter().any(|s| s.entity_id() == *id));
        self.sidebars
            .entry(session.entity_id())
            .or_insert_with(|| cx.new(|cx| Sidebar::new(session.clone(), cx)))
            .clone()
    }

    /// The window's chrome for `session` and what it hears from it.
    fn make_ready(
        &mut self,
        session: Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Ready {
        let sidebar = self.sidebar_of(&session, cx);
        sidebar.update(cx, |s, _| s.set_split_clicks());
        let sub = cx.observe_in(&session, window, |this, _, window, cx| {
            this.refresh_rail_icon(cx);
            this.apply_restores(window, cx);
            this.sync_chat(window, cx);
            this.record_visit(cx);
            this.apply_pending_reveal(cx);
            cx.notify();
        });
        let events = cx.subscribe_in(
            &session,
            window,
            |this, session, ev: &SessionEvent, window, cx| match ev {
                SessionEvent::Interact => this.sync_interact(window, cx),
                SessionEvent::ShowScheduled => this.open_scheduled(window, cx),
                SessionEvent::ShowReminders => this.open_reminders(window, cx),
                SessionEvent::Picked(_) => {
                    // First, as it may be on screen in another pane: this one
                    // keeps its view then.
                    this.sync_chat(window, cx);
                    // Picking a conversation leaves Threads, Later and the pins.
                    this.set_collection(None, cx);
                    this.in_pane(cx, |p, _| p.pins = None);
                    this.focus_composer(window, cx);
                    cx.notify();
                }
                SessionEvent::ShowThreads => this.open_collection(true, window, cx),
                SessionEvent::ShowLater => this.open_collection(false, window, cx),
                SessionEvent::ShowDrafts => this.open_drafts(window, cx),
                SessionEvent::ShowPeople => this.open_people(window, cx),
                SessionEvent::ShowFiles => this.open_files(window, cx),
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
                SessionEvent::GroupOpened(_) => this.group_opened(window, cx),
                SessionEvent::GroupFailed(why) => this.group_failed(why, cx),
                SessionEvent::ShowProfile => this.open_profile_panel(window, cx),
                SessionEvent::ShowUserGroup(id) => this.open_group_panel(id.clone(), window, cx),
                SessionEvent::AdminFinished { call, result } => {
                    this.admin_finished(call, result, window, cx)
                }
                SessionEvent::FileOpened(f) => {
                    if let Some(ws) = this.workspaces.read(cx).shown_in(this.window_id).cloned() {
                        this.nav.opened_file(ws, f.gallery.clone(), f.code);
                    }
                }
                _ => {}
            },
        );
        let sidebar_events = cx.subscribe_in(
            &sidebar,
            window,
            |this, _, ev: &components::SidebarEvent, window, cx| match ev {
                components::SidebarEvent::ContextMenu {
                    conversation,
                    position,
                } => this.open_conversation_menu(conversation.clone(), *position, window, cx),
                components::SidebarEvent::OpenInSplit(c) => {
                    this.open_in_split(c.clone(), window, cx)
                }
                components::SidebarEvent::QuickSwitch => this.open_quick_switcher(window, cx),
                components::SidebarEvent::NewMessage => {
                    this.open_switcher(components::SwitchScope::Compose, window, cx)
                }
                components::SidebarEvent::BrowseChannels => this.browse_channels(window, cx),
                components::SidebarEvent::BrowsePeople => {
                    this.open_switcher(components::SwitchScope::People, window, cx)
                }
                components::SidebarEvent::WorkspaceMenu { position } => {
                    let at = *position;
                    this.press_menu_button(MenuButton::Workspace, window, cx, |this, w, cx| {
                        this.open_sidebar_workspace_menu(at, w, cx)
                    })
                }
            },
        );
        Ready {
            session,
            sidebar,
            _sub: sub,
            _events: events,
            _sidebar_events: sidebar_events,
        }
    }

    /// The focused pane goes to another workspace: unsent text and the old
    /// thread viewer go with the one it had.
    fn leave_session(&mut self, cx: &mut Context<Self>) {
        if self.ready.is_none() {
            return;
        }
        // The chat is dropped next, and the thread panel with it.
        let chat = self.shown(cx).chat.as_ref().map(|chat| {
            let key = DraftKey {
                conversation: chat.conversation.clone(),
                thread: None,
            };
            (key, chat.composer.clone())
        });
        // The other panes and the thread panel are saved as they are.
        let shown = chat.as_ref().map(|(_, composer)| composer.entity_id());
        self.save_drafts_but(shown, cx).detach();
        if let (Some(session), Some((key, composer))) = (self.shown(cx).session.clone(), chat) {
            leave_composer(&session, &composer, key, cx);
        }
        self.close_right(cx);
        self.release_leaving(cx);
        self.set_collection(None, cx);
    }

    /// Shows `session` (the manager's active one): sidebar, timeline and composer.
    fn show_session(
        &mut self,
        session: Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An admin dialog acts on the workspace it opened in: it goes with it.
        self.admin = None;
        self.app_form = None;
        let ready = self.make_ready(session.clone(), window, cx);
        // A focused pane that shows this session already keeps what it holds.
        let kept = self.shown(cx).session.as_ref() == Some(&session);
        let renewed = (self.is_split() && self.renews_shown(&session, cx))
            .then(|| self.kept(self.tree.focused(), cx));
        if !kept {
            self.leave_session(cx);
            // The pane it fills is the focused one: nothing in it is beside.
            session.update(cx, |s, _| s.set_selected_beside(false));
            self.in_pane(cx, |p, _| p.show_session(session.clone()));
        }
        self.ready = Some(ready);
        self.phase = Phase::Ready;
        self.rail_probe = None;
        self.refresh_rail_icon(cx);
        if let Some(Kept::Thread(_) | Kept::Nothing) = &renewed {
            self.leave_empty(self.pane(), &session, cx);
            self.note_selection(session, true, cx);
        }
        if let Some(Kept::Thread(root)) = renewed {
            self.open_thread_panel(root, window, cx);
        }
        // A restored session may already have a conversation open.
        self.await_next_opened(cx);
        self.sync_chat(window, cx);
        if self.is_split() {
            self.hold_panes(None, window, cx);
        }
        self.record_visit(cx);
        self.apply_pending_reveal(cx);
        if self.shown(cx).chat.is_none() {
            if self.is_split() {
                self.focus_shown(window, cx);
            } else {
                window.focus(&self.focus, cx);
            }
        }
        // The workspace's open form (one a background workspace's app opened
        // meanwhile) shows now.
        self.sync_interact(window, cx);
        cx.notify();
    }

    /// Reads the workspace icon again from the account row when the workspace
    /// name or connection changed since the last read (a few times per start).
    fn refresh_rail_icon(&mut self, cx: &mut Context<Self>) {
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        let probe = {
            let state = ready.session.read(cx).state();
            (
                state.name.clone(),
                matches!(state.connection, domain::Connection::Online),
            )
        };
        if self.rail_probe.as_ref() == Some(&probe) {
            return;
        }
        self.rail_probe = Some(probe);
        let Some(ws) = self.account.clone() else {
            return;
        };
        self.rail_icon = self
            .registry
            .factory_for(&ws)
            .and_then(|f| f.account_info().into_iter().find(|a| a.key == ws))
            .and_then(|a| a.icon);
    }

    /// Perf driver: empties the right column the way switching panels does.
    #[cfg(feature = "fixture")]
    pub fn perf_close_right(&mut self, cx: &mut Context<Self>) {
        self.close_right(cx);
        cx.notify();
    }

    /// Perf driver: fills the composer with `text` and focuses it.
    #[cfg(feature = "fixture")]
    pub fn perf_prepare_composer(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.shown(cx).chat.as_ref() else {
            return;
        };
        let composer = chat.composer.clone();
        composer.update(cx, |c, cx| c.set_text(text.to_string(), cx));
        let focus = composer.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Shows the timeline and composer for the session's selected conversation.
    fn sync_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut opened = None;
        self.sync_chat_inner(&mut opened, window, cx);
        self.uncover_opened(window, cx);
        self.sync_covered(window, cx);
        if let Some(c) = opened {
            let session = self.session().cloned();
            if let Some(session) = session {
                self.ask_canvas(session, c, cx);
            }
        }
    }

    /// Asks the provider whether `c` has a canvas, once per open, and keeps
    /// the answer on the open pane only while `c` stays the open conversation.
    fn ask_canvas(
        &mut self,
        session: Entity<WorkspaceSession>,
        c: ConversationId,
        cx: &mut Context<Self>,
    ) {
        let has_tabs = session
            .read(cx)
            .state()
            .conversations
            .get(&c)
            .is_some_and(components::header::has_tabs);
        if !has_tabs || !components::TimelineSource::capabilities(session.read(cx)).canvases {
            return;
        }
        let root = cx.entity().downgrade();
        let asked = c.clone();
        let asking = session.clone();
        let done: components::CanvasIdDone = Box::new(move |id, cx| {
            cx.defer(move |cx| {
                root.update(cx, |this, cx| this.set_canvas(asking, asked, id, cx))
                    .ok();
            });
        });
        session.update(cx, |s, cx| {
            components::CanvasSource::load_conversation_canvas(s, c, done, cx)
        });
    }

    /// Takes the answer of [`Self::ask_canvas`] for `c`. A late `None` while
    /// the Canvas tab is shown drops the tab and its view for Messages. The
    /// pane that asked may have lost the focus meanwhile.
    pub fn set_canvas(
        &mut self,
        asking: Entity<WorkspaceSession>,
        c: ConversationId,
        id: Option<domain::FileId>,
        cx: &mut Context<Self>,
    ) {
        // None shows it: the user moved on while the answer was on its way.
        // Conversation ids repeat across workspaces: the asking one's pane.
        let shows = |(id, p): &(&PaneId, &Entity<PaneView>)| {
            let chat = p.read(cx).chat.as_ref();
            chat.is_some_and(|chat| chat.conversation == c)
                && self.pane_session(**id, cx).as_ref() == Some(&asking)
        };
        let Some(pane) = self.panes.iter().find(shows).map(|(_, p)| p.clone()) else {
            return;
        };
        let changed = pane.update(cx, |p, _| {
            let Some(chat) = p.chat.as_mut() else {
                return false;
            };
            if chat.canvas == id {
                return false;
            }
            chat.canvas = id;
            if chat.canvas.is_none() {
                chat.canvas_view = None;
            }
            true
        });
        if changed {
            cx.notify();
        }
    }

    fn sync_chat_inner(
        &mut self,
        opened: &mut Option<ConversationId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        // A split pane with nothing in it takes only what is opened in it.
        if let Some(opens) = self.shown(cx).content.waiting() {
            if ready.session.read(cx).opens() == opens {
                return;
            }
            // Already on screen: its pane takes the focus, this one stays empty.
            if let Some(selected) = ready.session.read(cx).selected()
                && let Some(other) = self.pane_showing(&ready.session, selected, cx)
            {
                self.focus_opened(other, window, cx);
                return;
            }
            // The conversation takes a thread pane's thread with it, unless
            // it is the thread's own: then the thread stays beside it.
            if let PaneContent::Thread { root, .. } = &self.shown(cx).content
                && ready.session.read(cx).selected() != Some(&root.conversation)
            {
                self.close_right(cx);
            }
            let Some(ready) = self.ready.as_ref() else {
                return;
            };
            self.in_pane(cx, |p, _| p.content = PaneContent::Filled);
            self.note_selection(ready.session.clone(), false, cx);
        }
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        let Some(selected) = ready.session.read(cx).selected().cloned() else {
            // The open conversation went away (left, archived) with nothing
            // to show next: no composer stays on it.
            if let Some(chat) = self.in_pane(cx, |p, _| p.chat.take()) {
                let key = DraftKey {
                    conversation: chat.conversation.clone(),
                    thread: None,
                };
                leave_composer(&ready.session, &chat.composer, key, cx);
                window.focus(&self.focus, cx);
                self.empty_when_split(window, cx);
            }
            return;
        };
        // One conversation is on screen once, whatever opened it.
        if self.is_split()
            && self.shown_conversation(cx) != Some(&selected)
            && let Some(other) = self.pane_showing(&ready.session, &selected, cx)
        {
            self.focus_opened(other, window, cx);
            return;
        }
        // Out of the pane while it changes, back in at the end.
        if let Some(mut chat) = self.in_pane(cx, |p, _| p.chat.take()) {
            if chat.conversation != selected {
                // Save the draft of the conversation being left, restore the new one.
                let key = DraftKey {
                    conversation: chat.conversation.clone(),
                    thread: None,
                };
                leave_composer(&ready.session, &chat.composer, key, cx);
                chat.conversation = selected.clone();
                // The canvas belongs to the conversation left.
                chat.canvas = None;
                chat.canvas_view = None;
                *opened = Some(selected.clone());
                // Another conversation leaves Threads, Later and the pins.
                self.set_collection(None, cx);
                self.in_pane(cx, |p, _| p.pins = None);
                if let Some(b) = &chat.bookmarks {
                    b.update(cx, |b, cx| b.set_conversation(selected.clone(), cx));
                }
                if let Some(h) = &chat.live_call {
                    h.update(cx, |h, cx| h.set_conversation(selected.clone(), cx));
                }
                chat.timeline
                    .update(cx, |t, cx| t.set_conversation(selected.clone(), cx));
                let can_admin = ready.session.read(cx).can_admin();
                let intro = channel_intro_actions(can_admin, selected.clone(), cx);
                chat.timeline
                    .update(cx, |t, cx| t.set_channel_intro_actions(intro, cx));
                chat.composer
                    .update(cx, |c, cx| c.set_conversation(selected.clone(), cx));
                restore_draft(&ready.session, &chat.composer, &selected, cx);
            }
            self.in_pane(cx, |p, _| p.chat = Some(chat));
        } else {
            let session = ready.session.clone();
            *opened = Some(selected.clone());
            let chat = self.new_chat(session, selected, window, cx);
            let focus = chat.composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            self.in_pane(cx, |p, _| p.chat = Some(chat));
        }
    }

    /// The views of conversation `selected` of `session`, for a pane.
    fn new_chat(
        &mut self,
        session: Entity<WorkspaceSession>,
        selected: ConversationId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Chat {
        let ws = session.read(cx).state().workspace.clone();
        let open_url = {
            let root = cx.entity().downgrade();
            Rc::new(move |url: String, window: &mut Window, cx: &mut App| {
                root.update(cx, |root, cx| root.open_link_url(url, window, cx))
                    .ok();
            })
        };
        let can_admin = session.read(cx).can_admin();
        let channel_intro = channel_intro_actions(can_admin, selected.clone(), cx);
        let (beside, split) = (session.clone(), session.clone());
        let pane = chat_pane::ChatPane::new(
            session,
            selected,
            window,
            cx,
            Some(open_url),
            move |this, root, window, cx| this.open_thread_from_timeline(&beside, root, window, cx),
            move |_, id, _, cx| crate::popout::open_conversation(ws.clone(), id.conversation, cx),
            move |this, root, window, cx| this.open_thread_in_split(&split, root, window, cx),
            channel_intro,
        );
        pane.timeline.update(cx, |t, _| t.set_split_host());
        Chat {
            conversation: pane.conversation,
            bookmarks: pane.bookmarks,
            live_call: pane.live_call,
            timeline: pane.timeline,
            composer: pane.composer,
            files: None,
            canvas: None,
            canvas_view: None,
            files_sub: None,
            _subs: pane.subs,
        }
    }

    /// Shows the Messages or Files tab of the open conversation and moves the
    /// focus into it (the composer, or the file list).
    pub fn show_tab(
        &mut self,
        tab: components::ConversationTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let Some(chat) = &self.shown(cx).chat else {
            return;
        };
        match tab {
            components::ConversationTab::Files => {
                let c = chat.conversation.clone();
                let forward_session = session.clone();
                let files = cx.new(|cx| {
                    components::FilesTab::new(session, components::FilesScope::Conversation(c), cx)
                });
                let sub = cx.subscribe_in(
                    &files,
                    window,
                    move |this, _, ev: &components::FilesTabEvent, window, cx| {
                        let components::FilesTabEvent::ForwardRequested { id, file } = ev;
                        crate::forward::open(
                            this,
                            forward_session.clone(),
                            id.clone(),
                            Some(file.to_string()),
                            window,
                            cx,
                        );
                    },
                );
                let focus = files.read(cx).focus_handle();
                self.in_pane(cx, |p, _| p.set_tab(Some((files, sub)), None));
                window.focus(&focus, cx);
            }
            components::ConversationTab::Canvas => {
                // Only where the conversation has a canvas.
                let Some(id) = chat.canvas.clone() else {
                    return;
                };
                let open_url = {
                    let root = cx.entity().downgrade();
                    std::rc::Rc::new(move |url: String, window: &mut Window, cx: &mut App| {
                        root.update(cx, |root, cx| root.open_link_url(url, window, cx))
                            .ok();
                    })
                };
                let view =
                    cx.new(|cx| components::CanvasView::new(session, id, Some(open_url), cx));
                let focus = view.read(cx).focus_handle();
                self.in_pane(cx, |p, _| p.set_tab(None, Some(view)));
                window.focus(&focus, cx);
            }
            components::ConversationTab::Messages => {
                let focus = chat.composer.read(cx).focus_handle(cx);
                self.in_pane(cx, |p, _| p.set_tab(None, None));
                window.focus(&focus, cx);
            }
        }
        cx.notify();
    }

    /// The Canvas tab's view, while it is the tab shown.
    pub fn canvas_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::CanvasView<WorkspaceSession>>> {
        self.shown(cx).chat.as_ref()?.canvas_view.as_ref()
    }

    /// The tab the open conversation shows.
    pub fn conversation_tab(&self, cx: &App) -> components::ConversationTab {
        match self.shown(cx).chat.as_ref() {
            Some(c) if c.files.is_some() => components::ConversationTab::Files,
            Some(c) if c.canvas_view.is_some() => components::ConversationTab::Canvas,
            _ => components::ConversationTab::Messages,
        }
    }

    /// The composer under the timeline, once a conversation is shown.
    pub fn composer<'a>(&self, cx: &'a App) -> Option<&'a Entity<Composer<WorkspaceSession>>> {
        self.shown(cx).chat.as_ref().map(|c| &c.composer)
    }

    /// Saves what the user changed in the conversation and thread composers as
    /// drafts (an emptied one deletes its draft). The task resolves once the
    /// store has them and what other windows saved before; quit awaits it.
    pub fn save_drafts(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.save_drafts_but(None, cx)
    }

    /// [`Self::save_drafts`] without the composer `left`, which the caller
    /// saves itself.
    fn save_drafts_but(
        &mut self,
        left: Option<gpui::EntityId>,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        // Each pane's text goes to its own workspace.
        let mut writes = Vec::new();
        for session in self.pane_sessions(cx) {
            for (key, composer) in self.draft_composers(&session, cx) {
                if Some(composer.entity_id()) == left {
                    continue;
                }
                let unsaved = composer.read(cx).unsaved_draft(cx);
                session.update(cx, |s, cx| s.save_unsaved(key, unsaved, cx));
            }
            writes.push(session.update(cx, |s, cx| s.writes_done(cx)));
        }
        cx.background_executor().spawn(async move {
            for write in writes {
                write.await;
            }
        })
    }

    /// A pop-out of the draft `key` is closing with `popout`, its composer:
    /// what is unsent there joins what this window holds, the pane's text
    /// first, and both are stored. `false` when this window holds nothing of
    /// its own to lose, which leaves the pop-out to store its text.
    pub(crate) fn join_closing_popout(
        &mut self,
        session: &Entity<WorkspaceSession>,
        key: &DraftKey,
        popout: &Entity<Composer<WorkspaceSession>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let composers = self.composers_of(session, key, cx);
        let typed = popout.read(cx).unsaved_draft(cx);
        let editing = popout.read(cx).external_editing();
        if typed.is_none() && !editing {
            return false;
        }
        // An untouched composer follows the stored draft by itself, unless an
        // editor is open over it.
        let pane_editing = composers.iter().any(|c| c.read(cx).external_editing());
        let unsent = composers.iter().find_map(|c| c.read(cx).unsaved_draft(cx));
        if unsent.is_none() && !pane_editing {
            return false;
        }
        let own = unsent.is_some();
        let here = match unsent {
            Some(unsent) => unsent.text,
            None => session.read(cx).draft(key).unwrap_or_default(),
        };
        let empty = here.text.trim().is_empty();
        if empty && !pane_editing {
            return false;
        }
        let there = typed.as_ref().map(|t| t.text.clone());
        let both = match typed {
            Some(typed) => split_popout::merged(&here, own, typed),
            None => here.clone(),
        };
        if !empty {
            popout.update(cx, |c, cx| c.join_external(&here, &both, true, cx));
        }
        if let Some(there) = there {
            for composer in composers {
                composer.update(cx, |c, cx| c.take_join(&there, &both, false, cx));
            }
        }
        session.update(cx, |s, cx| s.set_draft(key.clone(), both, cx));
        true
    }

    /// What the composers of `session` on screen hold as drafts, one waiting
    /// behind a message edit included.
    fn composer_texts(
        &self,
        session: &Entity<WorkspaceSession>,
        cx: &App,
    ) -> Vec<(DraftKey, domain::ComposedText)> {
        self.draft_composers(session, cx)
            .into_iter()
            .map(|(key, c)| (key, c.read(cx).draft_text(cx)))
            .collect()
    }

    /// The conversation and thread composers on screen, by draft: those of
    /// every pane, so a change reaches the ones without the focus too.
    fn draft_composers(
        &self,
        session: &Entity<WorkspaceSession>,
        cx: &App,
    ) -> Vec<(DraftKey, Entity<Composer<WorkspaceSession>>)> {
        let mut open = Vec::new();
        for (id, pane) in &self.panes {
            if self.pane_session(*id, cx).as_ref() != Some(session) {
                continue;
            }
            let pane = pane.read(cx);
            if let Some(chat) = &pane.chat {
                let key = DraftKey {
                    conversation: chat.conversation.clone(),
                    thread: None,
                };
                open.push((key, chat.composer.clone()));
            }
            if let Some(RightPanel::Thread(t)) = &pane.right {
                let panel = t.panel.read(cx);
                open.push((thread_key(panel.root()), panel.composer().clone()));
            }
        }
        open
    }

    /// The drafts a composer of `session` holds text for, in any main window,
    /// pop-out or the call window's chat. Only reads: counting must change no draft.
    fn composing_drafts(
        &self,
        session: &Entity<WorkspaceSession>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> std::collections::HashSet<DraftKey> {
        let mut texts = self.composer_texts(session, cx);
        let own = window.window_handle();
        for other in cx.windows() {
            if other == own {
                continue;
            }
            if let Some(other) = other.downcast::<RootView>() {
                let theirs = other.update(cx, |v, _, cx| v.composer_texts(session, cx));
                texts.extend(theirs.unwrap_or_default());
            } else if let Some(call) = other.downcast::<crate::call_window::CallWindow>() {
                let chat = call.update(cx, |v, _, cx| v.chat_text(session, cx));
                texts.extend(chat.ok().flatten());
            }
        }
        texts.extend(crate::popout::composer_texts_of(session, cx));
        texts
            .into_iter()
            .filter(|(_, text)| domain::can_send(&text.text))
            .map(|(key, _)| key)
            .collect()
    }

    /// `sidebar::NextUnread` from anywhere in the window: opens the next unread conversation.
    fn next_unread(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &self.ready else { return };
        let next = {
            let s = r.session.read(cx);
            components::next_unread(&SidebarSource::rows(s, cx), s.selected())
        };
        if let Some(id) = next {
            r.session.update(cx, |s, cx| s.open(id, cx));
        }
    }

    /// `sidebar::PrevUnread` from anywhere in the window: opens the previous unread conversation.
    pub(crate) fn prev_unread(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &self.ready else { return };
        let prev = {
            let s = r.session.read(cx);
            components::prev_unread(&SidebarSource::rows(s, cx), s.selected())
        };
        if let Some(id) = prev {
            r.session.update(cx, |s, cx| s.open(id, cx));
        }
    }

    /// `sidebar::NextConversation` / `PrevConversation` from anywhere in the
    /// window: opens the neighbour in sidebar order.
    pub(crate) fn step_conversation(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(r) = &self.ready else { return };
        let target = {
            let s = r.session.read(cx);
            components::adjacent_conversation(&SidebarSource::rows(s, cx), s.selected(), forward)
        };
        if let Some(id) = target {
            r.session.update(cx, |s, cx| s.open(id, cx));
        }
    }

    /// Whether a window-level overlay or dialog is open (not a panel or the
    /// aggregate views): the global navigation keys leave the key to it.
    fn overlay_open(&self) -> bool {
        self.switcher.is_some()
            || self.status.is_some()
            || self.app_form.is_some()
            || self.delete_confirm.is_some()
            || self.app_confirm.is_some()
            || self.admin.is_some()
            || self.menu.is_some()
            || self.command_palette.is_some()
            || self.shortcuts_sheet.is_some()
            || self.tour.is_some()
    }

    /// `workspace::MarkConversationRead` (Escape, no context): marks the shown
    /// conversation read, but only when nothing else wants the key: no panel,
    /// view or overlay is open, the focus is in the chat and the conversation
    /// is unread. Returns whether it acted; otherwise the caller propagates.
    fn mark_shown_read(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(r) = &self.ready else { return false };
        let pane = self.shown(cx);
        let Some(chat) = &pane.chat else { return false };
        if self.overlay_open()
            || self.aggregate.is_some()
            || pane.right.is_some()
            || pane.collection.is_some()
            || pane.pins.is_some()
        {
            return false;
        }
        // The composer runs `composer::Cancel` first and only propagates when it
        // has nothing to close. The timeline's own Escape handlers (actions menu,
        // "Remind me" presets) are key-down listeners that run after
        // key bindings: leave the key to them while one is open, and act only
        // when the timeline root itself holds the focus.
        let timeline = chat.timeline.read(cx);
        let in_chat = chat.composer.focus_handle(cx).contains_focused(window, cx)
            || (timeline.focus_handle(cx).is_focused(window) && !timeline.has_open_overlay());
        let unread = r
            .session
            .read(cx)
            .state()
            .conversations
            .get(&chat.conversation)
            .is_some_and(|c| c.unread);
        if !in_chat || !unread {
            return false;
        }
        let c = chat.conversation.clone();
        r.session
            .update(cx, |s, cx| s.mark_conversation_read(&c, cx));
        true
    }

    /// `workspace::MarkAllRead` (Shift+Escape): shows the Unreads view with
    /// its "Mark all read" confirmation. Nothing is marked until it is confirmed.
    fn ask_mark_all_read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready.is_none() || self.overlay_open() {
            cx.propagate();
            return;
        }
        // Asking for the open kind would close it: only open when it is not.
        if self.aggregate_kind() != Some(AggregateKind::Unreads) {
            self.open_aggregate(AggregateKind::Unreads, window, cx);
        }
        if let Some(view) = self.aggregate.as_ref().map(|a| a.view.clone()) {
            view.update(cx, |v, cx| v.request_mark_all_read(cx));
        }
    }

    /// `store::RebuildCache`: only offered (and only acts) while the store is unreadable.
    fn rebuild_cache(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &self.ready {
            r.session.update(cx, |s, cx| {
                if s.store_health() == StoreHealth::Unreadable {
                    s.rebuild_cache(cx);
                }
            });
        }
    }

    /// The open search screen, if any.
    pub fn search_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<SearchPanel<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::Search(panel) => Some(panel),
            _ => None,
        }
    }

    /// The open delete confirmation, if any.
    pub fn delete_confirm(&self) -> Option<&crate::delete_confirm::DeleteConfirm> {
        self.delete_confirm.as_ref()
    }

    /// The open forward dialog, if any.
    pub fn forward_dialog(&self) -> Option<&Entity<components::ForwardDialog>> {
        self.forward.as_ref().map(|p| p.dialog())
    }

    /// The open app confirmation (remove a workspace, delete all data), if any.
    pub fn app_confirm_dialog(&self) -> Option<&Entity<components::ConfirmDialog>> {
        self.app_confirm.as_ref().map(|pane| pane.dialog())
    }

    /// The timeline of the shown conversation, once there is one.
    pub fn timeline<'a>(&self, cx: &'a App) -> Option<&'a Entity<Timeline<WorkspaceSession>>> {
        self.shown(cx).chat.as_ref().map(|c| &c.timeline)
    }

    /// The open catch-up of the shown workspace, if any.
    pub fn catch_up_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::catch_up::CatchUpView>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::CatchUp(v, _) => Some(v),
            _ => None,
        }
    }

    /// Opens the catch-up of the shown workspace in the centre column and
    /// starts summarising; asking again while it is open closes it.
    pub fn open_catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.catch_up_view(cx).is_some() {
            self.set_collection(None, cx);
            self.focus_chat_or_root(window, cx);
            cx.notify();
            return;
        }
        self.aggregate = None;
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.close_right_for_view(window, cx);
        self.in_pane(cx, |p, _| p.pins = None);
        // Drop an older run before the new one starts.
        self.set_collection(None, cx);
        let view = cx.new(|cx| {
            components::catch_up::CatchUpView::new(components::catch_up::CatchUpData::new(""), cx)
        });
        let run = crate::catch_up::start(&view, &session, cx);
        let sub = cx.subscribe_in(&view, window, Self::on_catch_up_event);
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.set_collection(
            Some(CollectionPane {
                kind: CollectionKind::CatchUp(view, run),
                _sub: sub,
            }),
            cx,
        );
        cx.notify();
    }

    fn on_catch_up_event(
        &mut self,
        view: &Entity<components::catch_up::CatchUpView>,
        ev: &components::catch_up::CatchUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use components::catch_up::CatchUpEvent as E;
        let Some(session) = self.session().cloned() else {
            return;
        };
        let mark = |c: ConversationId, ts: domain::MessageTs, cx: &mut Context<Self>| {
            session.update(cx, |s, cx| {
                s.apply(
                    domain::Input::MarkRead {
                        conversation: c,
                        ts,
                    },
                    cx,
                )
            });
        };
        match ev {
            E::Close => {
                self.set_collection(None, cx);
                self.focus_chat_or_root(window, cx);
                cx.notify();
            }
            E::OpenChannel(c) => {
                self.set_collection(None, cx);
                let c = c.clone();
                session.update(cx, |s, cx| s.open(c, cx));
                self.focus_composer(window, cx);
                cx.notify();
            }
            E::MarkRead {
                conversation,
                latest,
            } => mark(conversation.clone(), latest.clone(), cx),
            E::MarkAllRead(all) => {
                for (c, ts) in all {
                    mark(c.clone(), ts.clone(), cx);
                }
            }
            E::Regenerate => {
                self.in_pane(cx, |p, cx| {
                    if let Some(CollectionPane {
                        kind: CollectionKind::CatchUp(_, run),
                        ..
                    }) = p.collection.as_mut()
                    {
                        // The old run goes first: its request is cancelled.
                        *run = None;
                        *run = crate::catch_up::start(view, &session, cx);
                    }
                });
            }
            E::OpenSettings => {
                crate::app_state::open_settings_page(cx, crate::settings_window::Page::Ai)
            }
        }
    }

    /// The open cross-workspace catch-up, if any.
    pub fn catch_up_all_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::catch_up_all::CatchUpAllView>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::CatchUpAll(v, _) => Some(v),
            _ => None,
        }
    }

    /// Opens the catch-up of every workspace in the centre column (beside
    /// All unreads and Later) and starts summarising the last 24 hours;
    /// asking again while it is open closes it.
    pub fn open_catch_up_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use components::catch_up_all::{CatchUpAllData, CatchUpAllView, CatchUpPeriod};
        if self.catch_up_all_view(cx).is_some() {
            self.set_collection(None, cx);
            self.focus_chat_or_root(window, cx);
            cx.notify();
            return;
        }
        self.aggregate = None;
        if self.ready.is_none() {
            return;
        }
        self.close_right_for_view(window, cx);
        self.in_pane(cx, |p, _| p.pins = None);
        // Drop an older run before the new one starts.
        self.set_collection(None, cx);
        let period = CatchUpPeriod::default();
        let view = cx.new(|cx| CatchUpAllView::new(CatchUpAllData::new(period), cx));
        let run = crate::catch_up_all::start(&view, &self.workspaces, period, cx);
        let sub = cx.subscribe_in(&view, window, Self::on_catch_up_all_event);
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.set_collection(
            Some(CollectionPane {
                kind: CollectionKind::CatchUpAll(view, run),
                _sub: sub,
            }),
            cx,
        );
        cx.notify();
    }

    fn on_catch_up_all_event(
        &mut self,
        view: &Entity<components::catch_up_all::CatchUpAllView>,
        ev: &components::catch_up_all::CatchUpAllEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use components::catch_up_all::CatchUpAllEvent as E;
        let restart = |this: &mut Self, cx: &mut Context<Self>| {
            let period = view.read(cx).data().period;
            let workspaces = this.workspaces.clone();
            this.in_pane(cx, |p, cx| {
                if let Some(CollectionPane {
                    kind: CollectionKind::CatchUpAll(_, run),
                    ..
                }) = p.collection.as_mut()
                {
                    // The old run goes first: its request is cancelled.
                    *run = None;
                    *run = crate::catch_up_all::start(view, &workspaces, period, cx);
                }
            });
        };
        match ev {
            E::Close => {
                self.set_collection(None, cx);
                self.focus_chat_or_root(window, cx);
                cx.notify();
            }
            E::Open {
                workspace,
                conversation,
            } => {
                self.set_collection(None, cx);
                self.open_aggregate_row(
                    workspace.clone(),
                    AggregateTarget::Conversation(conversation.clone()),
                    window,
                    cx,
                );
            }
            E::OpenThread { workspace, root } => {
                self.set_collection(None, cx);
                self.open_aggregate_row(
                    workspace.clone(),
                    AggregateTarget::Message(root.clone()),
                    window,
                    cx,
                );
            }
            E::Period(_) | E::Regenerate => restart(self, cx),
            E::OpenSettings => {
                crate::app_state::open_settings_page(cx, crate::settings_window::Page::Ai)
            }
        }
    }

    /// The open cross-workspace view, if any.
    pub fn aggregate_view(&self) -> Option<&Entity<AggregateView<Workspaces>>> {
        self.aggregate.as_ref().map(|a| &a.view)
    }

    /// The open cross-workspace view's kind, if any.
    pub fn aggregate_kind(&self) -> Option<AggregateKind> {
        self.aggregate.as_ref().map(|a| a.kind)
    }

    /// Opens a cross-workspace view over the window; asking for the open one
    /// closes it again. Nothing is marked read by looking.
    pub fn open_aggregate(
        &mut self,
        kind: AggregateKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ready.is_none() {
            return;
        }
        if self.aggregate_kind() == Some(kind) {
            self.close_aggregate(window, cx);
            return;
        }
        let w = self.workspaces.clone();
        let view = cx.new(|cx| AggregateView::new(kind, w, cx));
        let sub = cx.subscribe_in(
            &view,
            window,
            |this, _, ev: &AggregateEvent, window, cx| match ev {
                AggregateEvent::Close => this.close_aggregate(window, cx),
                AggregateEvent::Open { workspace, target } => {
                    this.open_aggregate_row(workspace.clone(), target.clone(), window, cx)
                }
                // Another Activity tab: that view replaces this one.
                AggregateEvent::Switch(kind) => this.open_aggregate(*kind, window, cx),
                AggregateEvent::OpenCollection { threads } => {
                    this.close_aggregate(window, cx);
                    this.open_collection(*threads, window, cx);
                }
            },
        );
        let focus = view.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.aggregate = Some(AggregatePane {
            kind,
            view,
            _sub: sub,
        });
        cx.notify();
    }

    fn close_aggregate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aggregate.take().is_none() {
            return;
        }
        if self.is_split() {
            self.focus_shown(window, cx);
        } else if self.shown(cx).chat.is_some() {
            self.focus_composer(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// A row of a cross-workspace view opens in its own workspace.
    fn open_aggregate_row(
        &mut self,
        ws: WorkspaceKey,
        target: AggregateTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.aggregate = None;
        if let Some(h) = self.window_for(&ws, cx) {
            cx.notify();
            return Self::forward(h, cx, move |root, window, cx| {
                root.open_aggregate_row(ws, target, window, cx)
            });
        }
        match target {
            AggregateTarget::Conversation(c) => self.navigate(ws, c, None, window, cx),
            AggregateTarget::Message(id) => {
                self.navigate(ws, id.conversation.clone(), Some(id), window, cx)
            }
            AggregateTarget::Thread(root) => self.navigate_thread(ws, root, None, window, cx),
            AggregateTarget::Schedule(_) => {
                self.show_here(&ws, Opening::Screen, cx);
                // The window shows the new workspace once the activation has settled.
                cx.defer_in(window, |this, window, cx| this.open_scheduled(window, cx));
            }
        }
        cx.notify();
    }

    /// The open Scheduled view, if any.
    pub fn scheduled_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<ScheduledView<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::Scheduled(v) => Some(v),
            _ => None,
        }
    }

    /// Opens the workspace's Scheduled view in the centre column.
    pub fn open_scheduled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.prepare_centre_view(cx);
        if self.scheduled_view(cx).is_none() {
            let view = cx.new(|cx| ScheduledView::new(session, cx));
            let sub =
                cx.subscribe_in(
                    &view,
                    window,
                    |this, _, ev: &ScheduledEvent, window, cx| match ev {
                        ScheduledEvent::Close => this.close_collection(window, cx),
                    },
                );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::Scheduled(view),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// The open Drafts view, if any.
    pub fn drafts_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::DraftsView<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::Drafts(v) => Some(v),
            _ => None,
        }
    }

    /// Opens the workspace's Drafts view in the centre column. The text in the
    /// composers on screen is saved first, so the list is current.
    pub fn open_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready.is_none() {
            return;
        }
        self.save_drafts(cx).detach();
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.prepare_centre_view(cx);
        if self.drafts_view(cx).is_none() {
            let view = cx.new(|cx| components::DraftsView::new(session, cx));
            let sub = cx.subscribe_in(
                &view,
                window,
                |this, _, ev: &components::DraftsEvent, window, cx| match ev {
                    components::DraftsEvent::Close => this.close_collection(window, cx),
                    components::DraftsEvent::Open(key) => this.open_draft(key.clone(), window, cx),
                },
            );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::Drafts(view),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// The open People directory, if any.
    pub fn people_directory<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::PeopleDirectory<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::People(v) => Some(v),
            _ => None,
        }
    }

    /// The open workspace Files page, if any.
    pub fn files_page<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::FilesPage<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::Files(v) => Some(v),
            _ => None,
        }
    }

    /// Opens the workspace Files page in the centre column, with the keyboard
    /// on its list.
    pub fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.prepare_centre_view(cx);
        if self.files_page(cx).is_none() {
            let view = cx.new(|cx| components::FilesPage::new(session, cx));
            let sub = cx.subscribe_in(
                &view,
                window,
                |this, _, ev: &components::FilesPageEvent, window, cx| match ev {
                    components::FilesPageEvent::Close => this.close_collection(window, cx),
                },
            );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::Files(view),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// The plugin panel shown in the right column, if any.
    pub fn plugin_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::plugin_panel::PluginPanel>> {
        match &self.shown(cx).right {
            Some(RightPanel::Plugin(p)) => Some(&p.panel),
            _ => None,
        }
    }

    /// Opens the workspace's People directory in the centre column, with the
    /// keyboard in its search field.
    pub fn open_people(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.prepare_centre_view(cx);
        if self.people_directory(cx).is_none() {
            let view = cx.new(|cx| components::PeopleDirectory::new(session, cx));
            let sub = cx.subscribe_in(
                &view,
                window,
                |this, _, ev: &components::PeopleEvent, window, cx| match ev {
                    components::PeopleEvent::Close => this.close_collection(window, cx),
                    components::PeopleEvent::Message { user, name } => {
                        this.message_person(user.clone(), name.to_string(), window, cx)
                    }
                    components::PeopleEvent::ViewProfile(u) => {
                        this.profile_from_people(u.clone(), window, cx)
                    }
                    components::PeopleEvent::ViewGroup(id) => {
                        if let Some(s) = this.ready.as_ref().map(|r| r.session.clone()) {
                            // The session's `ShowUserGroup` event opens the panel.
                            s.update(cx, |s, cx| s.show_user_group(id.clone(), cx));
                        }
                    }
                },
            );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::People(view),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// Shows `u`'s profile in the right column beside the directory, which
    /// stays open (query, filters, scroll) in the centre.
    fn profile_from_people(
        &mut self,
        u: domain::UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ready) = self.ready.as_ref() else {
            return;
        };
        let session = ready.session.clone();
        session.update(cx, |s, cx| s.show_profile(u, cx));
        self.open_profile_panel(window, cx);
    }

    /// Closes the centre view (Escape or its close button) and gives the
    /// keyboard to the composer.
    fn close_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_collection(None, cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Gives the keyboard to the open centre view.
    fn focus_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.shown(cx).collection.as_ref() else {
            return;
        };
        let focus = c.kind.focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Opens the direct message with `u` in the shown workspace, or starts
    /// one: the window waits for the provider (`direct_opened`) and says so
    /// when it cannot (`direct_failed`, or no support at all).
    fn message_person(
        &mut self,
        u: domain::UserId,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.account.clone() else {
            return;
        };
        let Some(session) = self.workspaces.read(cx).session(&ws) else {
            return;
        };
        let state = session.read(cx).state();
        let has_dm = state
            .conversations
            .values()
            .any(|c| c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(&u));
        if !has_dm {
            self.start_direct(ws, &session, u, name, cx);
            return;
        }
        session.update(cx, |s, cx| s.open_direct_now(u, cx));
        cx.defer_in(window, |this, window, cx| this.focus_composer(window, cx));
    }

    /// Asks the provider for a new direct message with `u`; the window waits
    /// for it (`direct_opened`, `direct_failed`), or says the provider cannot.
    /// It opens in the window of `ws` and the pane that shows it, else the
    /// focused pane switches to `ws` first.
    fn start_direct(
        &mut self,
        ws: WorkspaceKey,
        session: &Entity<WorkspaceSession>,
        u: domain::UserId,
        name: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(h) = self.window_for(&ws, cx) {
            let session = session.clone();
            return Self::forward(h, cx, move |root, _, cx| {
                root.start_direct(ws, &session, u, name, cx)
            });
        }
        if !session.read(cx).state().caps.open_direct {
            let l = i18n::gpui::localizer(cx);
            let said = t!(l, "shell-dm-unsupported", person = name).into_owned();
            say_failed("shell-dm-failed", said, cx);
            return;
        }
        components::Toasts::remove(cx, "shell-dm-failed");
        if self.workspaces.read(cx).shown_in(self.window_id) != Some(&ws) {
            self.show_here(&ws, Opening::Workspace, cx);
        }
        self.pending_dms.push((ws, u.clone(), name, None));
        session.update(cx, |s, cx| s.open_direct_now(u, cx));
    }

    /// Opens the conversation or thread of a draft, with the draft in its
    /// composer and the keyboard there.
    fn open_draft(&mut self, key: DraftKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.account.clone() else {
            return;
        };
        self.set_collection(None, cx);
        match key.thread {
            Some(ts) => {
                let root = MessageId {
                    conversation: key.conversation,
                    ts,
                };
                self.navigate_thread(ws, root, None, window, cx);
            }
            None => {
                self.navigate(ws, key.conversation, None, window, cx);
                cx.defer_in(window, |this, window, cx| this.focus_composer(window, cx));
            }
        }
        cx.notify();
    }

    /// The composers this window shows for the draft `key`: the chat's and the
    /// open thread's. Pop-outs subscribe to their session themselves.
    fn composers_of(
        &self,
        session: &Entity<WorkspaceSession>,
        key: &DraftKey,
        cx: &App,
    ) -> Vec<Entity<Composer<WorkspaceSession>>> {
        self.draft_composers(session, cx)
            .into_iter()
            .filter(|(k, _)| k == key)
            .map(|(_, composer)| composer)
            .collect()
    }

    /// A draft deleted from the Drafts view empties every composer showing it
    /// (the main window's and pop-outs'), so leaving one does not save it back.
    /// A thread panel can sit beside the Drafts view, so the open thread's
    /// composer is emptied too when its root matches.
    fn clear_deleted_draft(
        &mut self,
        session: &Entity<WorkspaceSession>,
        key: &DraftKey,
        cx: &mut Context<Self>,
    ) {
        let mut composers = self.composers_of(session, key, cx);
        let ws = session.read(cx).state().workspace.clone();
        composers.extend(crate::popout::composers_for(&ws, key, cx));
        for c in composers {
            c.update(cx, |c, cx| c.discard_draft(cx));
        }
    }

    /// An external editor that outlived its composer exited: every composer
    /// showing the draft (the chat, the thread panel) takes the
    /// result while it still shows the text stored when the draft was left;
    /// one with newer text keeps it. With a composer shown, the stored draft is
    /// left to the composers, which save it when they leave. With none shown
    /// the session decides (see `WorkspaceSession::late_editor_draft`).
    fn apply_late_editor_draft(
        &mut self,
        session: &Entity<WorkspaceSession>,
        late: &crate::session::LateDraft,
        cx: &mut Context<Self>,
    ) {
        let key = &late.key;
        let composers = self.composers_of(session, key, cx);
        // Pop-outs take it themselves (they subscribe to their session).
        if composers.is_empty() {
            return;
        }
        session.update(cx, |s, _| s.claim_late_draft(key.clone()));
        for c in composers {
            c.update(cx, |c, cx| {
                c.take_late_edit(&late.baseline, &late.text, cx);
            });
        }
    }

    /// Another window or device changed a draft: the composer on screen for it
    /// (the conversation's, the open thread's) takes the new text only while
    /// it still holds the old draft; one typed in since wins and is saved when
    /// left. Pop-outs subscribe to the session themselves.
    fn apply_remote_draft_change(
        &mut self,
        session: &Entity<WorkspaceSession>,
        late: &crate::session::LateDraft,
        cx: &mut Context<Self>,
    ) {
        let key = &late.key;
        let composers = self.composers_of(session, key, cx);
        for c in composers {
            c.update(cx, |c, cx| {
                c.take_remote_edit(&late.baseline, &late.text, cx);
            });
        }
    }

    /// The direct message New message asked for is open: its composer gets
    /// the keyboard once the window shows it.
    pub(super) fn direct_opened(
        &mut self,
        session: &Entity<WorkspaceSession>,
        u: &domain::UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The same user id can be somebody else in another workspace.
        let ws = session.read(cx).state().workspace.clone();
        let waiting = self.pending_dms.len();
        self.pending_dms.retain(|(w, p, ..)| w != &ws || p != u);
        let focused = self.ready.as_ref().is_some_and(|r| &r.session == session);
        if self.pending_dms.len() < waiting && focused {
            cx.defer_in(window, |this, window, cx| this.focus_composer(window, cx));
        }
    }

    /// The direct message New message asked for could not be opened: say so.
    pub(super) fn direct_failed(
        &mut self,
        session: &Entity<WorkspaceSession>,
        u: &domain::UserId,
        why: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The same person asked for twice fails once for both.
        let ws = session.read(cx).state().workspace.clone();
        let (failed, waiting): (Vec<_>, _) = std::mem::take(&mut self.pending_dms)
            .into_iter()
            .partition(|(w, p, ..)| w == &ws && p == u);
        self.pending_dms = waiting;
        let Some(name) = failed.first().map(|(_, _, name, _)| name.clone()) else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let reason = why.to_string();
        let said = t!(l, "shell-dm-failed", person = name, reason = reason).into_owned();
        say_failed("shell-dm-failed", said, cx);
        for id in failed.into_iter().filter_map(|(.., pane)| pane) {
            self.slide_closed(id, window, cx, |this, window, cx| {
                this.discard_empty_pane(id, window, cx)
            });
        }
    }

    /// The open centre view (Threads, Later, Scheduled, ...), if any.
    pub fn collection_open(&self, cx: &App) -> bool {
        self.shown(cx).collection.is_some()
    }

    /// Whether the right column holds a panel (a test hook).
    #[doc(hidden)]
    pub fn right_panel_open(&self, cx: &App) -> bool {
        self.shown(cx).right.is_some()
    }

    /// The workspace view open in the centre column, if it has a sidebar row
    /// (a test hook).
    #[doc(hidden)]
    pub fn open_collection_kind(&self, cx: &App) -> Option<components::SidebarView> {
        self.shown(cx).collection.as_ref()?.kind.sidebar_view()
    }

    /// The open pins popover, if any.
    pub fn pins_popover<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<PinsPopover<WorkspaceSession>>> {
        self.shown(cx).pins.as_ref().map(|p| &p.popover)
    }

    /// Opens the Threads view (`threads`) or the Later view in the centre column.
    pub fn open_collection(&mut self, threads: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.close_right_for_view(window, cx);
        self.in_pane(cx, |p, _| p.pins = None);
        let (kind, focus, sub) = if threads {
            let view = cx.new(|cx| ThreadsView::new(session, cx));
            let focus = view.read(cx).focus_handle(cx);
            let sub = cx.subscribe_in(&view, window, Self::on_collection_event);
            (CollectionKind::Threads(view), focus, sub)
        } else {
            let view = cx.new(|cx| SavedView::new(session, cx));
            let focus = view.read(cx).focus_handle(cx);
            let sub = cx.subscribe_in(&view, window, Self::on_collection_event);
            (CollectionKind::Later(view), focus, sub)
        };
        window.focus(&focus, cx);
        self.set_collection(Some(CollectionPane { kind, _sub: sub }), cx);
        cx.notify();
    }

    fn on_collection_event<V: 'static>(
        &mut self,
        _: &Entity<V>,
        ev: &CollectionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            CollectionEvent::Close => self.close_collection(window, cx),
            CollectionEvent::OpenMessage(id) => {
                self.set_collection(None, cx);
                self.open_hit(id.clone(), cx);
                self.focus_composer(window, cx);
            }
            CollectionEvent::OpenThread(root) => self.open_thread_panel(root.clone(), window, cx),
        }
    }

    /// What a Later or pins row does: leaves the view and shows the message.
    /// Test helper: the rows themselves emit the same event.
    #[doc(hidden)]
    pub fn open_collection_message(
        &mut self,
        id: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_collection_event(&cx.entity(), &CollectionEvent::OpenMessage(id), window, cx);
    }

    /// The composer when a conversation is open, else the window root: where
    /// the keyboard goes once an overlay (the tour) lets go of focus.
    fn focus_chat_or_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown(cx).chat.is_some() {
            self.focus_composer(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chat) = self.shown(cx).chat.as_ref() {
            let focus = chat.composer.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Opens the pins popover of `c` under the header; asking again closes it.
    pub fn toggle_pins(&mut self, c: ConversationId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        if self.in_pane(cx, |p, _| p.pins.take()).is_some() {
            self.focus_composer(window, cx);
            cx.notify();
            return;
        }
        let popover = cx.new(|cx| PinsPopover::new(session, c, cx));
        let sub = cx.subscribe_in(
            &popover,
            window,
            |this, _, ev: &CollectionEvent, window, cx| match ev {
                CollectionEvent::Close => {
                    this.in_pane(cx, |p, _| p.pins = None);
                    this.sync_chat(window, cx);
                    this.focus_composer(window, cx);
                    cx.notify();
                }
                CollectionEvent::OpenMessage(id) => this.open_hit(id.clone(), cx),
                CollectionEvent::OpenThread(root) => {
                    this.open_thread_panel(root.clone(), window, cx)
                }
            },
        );
        let focus = popover.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let pins = PinsPane { popover, _sub: sub };
        self.in_pane(cx, |p, _| p.pins = Some(pins));
        cx.notify();
    }

    /// The open Reminders view, if any.
    pub fn reminders_view<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<RemindersView<WorkspaceSession>>> {
        match &self.shown(cx).collection.as_ref()?.kind {
            CollectionKind::Reminders(v) => Some(v),
            _ => None,
        }
    }

    /// Opens the workspace's Reminders view in the centre column.
    pub fn open_reminders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.prepare_centre_view(cx);
        if self.reminders_view(cx).is_none() {
            let view = cx.new(|cx| RemindersView::new(session, cx));
            let sub =
                cx.subscribe_in(
                    &view,
                    window,
                    |this, _, ev: &RemindersEvent, window, cx| match ev {
                        RemindersEvent::Close => this.close_collection(window, cx),
                        RemindersEvent::OpenMessage(id) => {
                            this.set_collection(None, cx);
                            this.open_hit(id.clone(), cx);
                            this.focus_composer(window, cx);
                        }
                    },
                );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::Reminders(view),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// Asks once about the overdue local schedules of workspace `key`: send
    /// them now, or keep them scheduled (the next launch asks again).
    fn ask_late(&mut self, key: WorkspaceKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.workspaces.read(cx).session(&key) else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let lines: Vec<String> = {
            let s = session.read(cx);
            let ids = s.late_prompt().unwrap_or_default();
            s.state()
                .local_schedules
                .iter()
                .filter(|item| ids.contains(&item.id))
                .map(|item| {
                    let label = ScheduledSource::conversation_label(s, &item.conversation, cx);
                    let text: String = item.text.chars().take(60).collect();
                    t!(l, "schedule-late-line", label = label, text = text).into_owned()
                })
                .collect()
        };
        if lines.is_empty() {
            return;
        }
        let title = t!(l, "schedule-late-title", count = lines.len()).into_owned();
        let detail = format!(
            "{}\n\n{}",
            t!(l, "schedule-late-detail", count = lines.len()),
            lines.join("\n")
        );
        let (keep, send) = (
            t!(l, "schedule-late-keep").into_owned(),
            t!(l, "schedule-late-send").into_owned(),
        );
        let answer = window.prompt(
            gpui::PromptLevel::Info,
            &title,
            Some(&detail),
            &[keep.as_str(), send.as_str()],
            cx,
        );
        cx.spawn(async move |_, cx| {
            let send = answer.await == Ok(1);
            session.update(cx, |s, cx| s.answer_late(send, cx));
        })
        .detach();
    }

    /// `workspace::Search`: opens the search screen in the centre column (or
    /// focuses it when already open).
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready.is_none() {
            return;
        }
        if self.search_panel(cx).is_none() {
            self.aggregate = None;
            let Some(session) = self.session().cloned() else {
                return;
            };
            self.prepare_centre_view(cx);
            let shown = self
                .shown(cx)
                .chat
                .as_ref()
                .and_then(|c| session.read(cx).state().conversations.get(&c.conversation))
                .map(|c| match c.kind {
                    domain::ConversationKind::Channel
                    | domain::ConversationKind::PrivateChannel => format!("#{}", c.name),
                    _ => format!("@{}", c.name),
                });
            let panel = cx.new(|cx| {
                let mut panel = match &shown {
                    Some(name) => SearchPanel::in_conversation(session, name, cx),
                    None => SearchPanel::new(session, cx),
                };
                panel.set_full();
                panel.set_split_clicks();
                panel
            });
            let sub = cx.subscribe_in(
                &panel,
                window,
                |this, _, ev: &SearchPanelEvent, window, cx| match ev {
                    SearchPanelEvent::Open(id) => {
                        this.leave_search(cx);
                        this.open_hit(id.clone(), cx);
                        this.focus_composer(window, cx);
                    }
                    SearchPanelEvent::OpenConversation(c) => {
                        this.leave_search(cx);
                        this.open_result(c.clone(), cx);
                        this.focus_composer(window, cx);
                    }
                    SearchPanelEvent::OpenPerson(u) => this.open_person(u.clone(), cx),
                    SearchPanelEvent::OpenInSplit(t) => this.open_hit_in_split(t, window, cx),
                    SearchPanelEvent::Close => this.close_search(window, cx),
                },
            );
            self.set_collection(
                Some(CollectionPane {
                    kind: CollectionKind::Search(panel),
                    _sub: sub,
                }),
                cx,
            );
        }
        self.focus_collection(window, cx);
        cx.notify();
    }

    /// Takes the search screen down, if it is the centre view.
    fn leave_search(&mut self, cx: &mut Context<Self>) {
        if self.search_panel(cx).is_some() {
            self.set_collection(None, cx);
            cx.notify();
        }
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_search(cx);
        self.focus_composer(window, cx);
    }

    /// Shows the hit's conversation with the message brought into view and
    /// highlighted (a jump: held messages scroll, others load around it).
    fn open_hit(&mut self, id: MessageId, cx: &mut Context<Self>) {
        let Some(ready) = &self.ready else { return };
        // Noted for the history entry; the jump itself scrolls and highlights.
        let ws = ready.session.read(cx).state().workspace.clone();
        self.pending_reveal = Some((ws, id.clone()));
        ready.session.update(cx, |s, cx| s.open_at(id, cx));
        self.apply_pending_reveal(cx);
    }

    fn apply_pending_reveal(&mut self, cx: &mut Context<Self>) {
        let Some((ws, id)) = self.pending_reveal.clone() else {
            return;
        };
        // Conversation ids repeat across workspaces.
        let session = self.pane_session(self.tree.focused(), cx);
        if session.is_none_or(|s| s.read(cx).state().workspace != ws) {
            return;
        }
        let Some(chat) = self.shown(cx).chat.as_ref() else {
            return;
        };
        if chat.conversation == id.conversation {
            let timeline = chat.timeline.clone();
            self.pending_reveal = None;
            timeline.update(cx, |t, cx| t.reveal(id, cx));
        }
    }

    fn open_result(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        let Some(ready) = &self.ready else { return };
        ready
            .session
            .update(cx, |s, cx| s.open_search_result(c, cx));
    }

    /// A person hit shows their profile (its "Message" button opens the DM).
    fn open_person(&mut self, u: domain::UserId, cx: &mut Context<Self>) {
        let Some(ready) = &self.ready else { return };
        ready.session.update(cx, |s, cx| s.show_profile(u, cx));
    }

    /// The open channel details panel, if any.
    pub fn details_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<ChannelDetailsPanel<WorkspaceSession>>> {
        match &self.shown(cx).right {
            Some(RightPanel::Details(p)) => Some(&p.panel),
            _ => None,
        }
    }

    /// Opens the channel details panel in the right column, or closes it.
    pub fn toggle_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = matches!(self.shown(cx).right, Some(RightPanel::Details(_)));
        if open {
            self.in_pane(cx, |p, _| p.right = None);
            self.focus_composer(window, cx);
            cx.notify();
        } else {
            self.show_details(components::DetailsTab::About, window, cx);
        }
    }

    /// Shows the channel details panel on `tab`: opens it, or only switches
    /// the tab when it is already open (never closes it).
    pub fn show_details(
        &mut self,
        tab: components::DetailsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.note_panel_opened(cx);
        if let Some(panel) = self.details_panel(cx).cloned() {
            panel.update(cx, |panel, cx| panel.set_tab(tab, cx));
            return;
        }
        self.close_right(cx);
        let panel = cx.new(|cx| {
            let mut panel = ChannelDetailsPanel::new(session, cx);
            panel.set_tab(tab, cx);
            panel
        });
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &ChannelDetailsEvent, window, cx| match ev {
                ChannelDetailsEvent::Edit
                | ChannelDetailsEvent::Invite
                | ChannelDetailsEvent::Leave
                | ChannelDetailsEvent::Archive => {
                    let open = this
                        .ready
                        .as_ref()
                        .and_then(|r| r.session.read(cx).selected().cloned());
                    if let Some(c) = open {
                        match ev {
                            ChannelDetailsEvent::Edit => this.edit_channel(c, window, cx),
                            ChannelDetailsEvent::Invite => this.invite_people(c, window, cx),
                            ChannelDetailsEvent::Leave => this.confirm_admin(c, false, window, cx),
                            ChannelDetailsEvent::Archive => this.confirm_admin(c, true, window, cx),
                            _ => {}
                        }
                    }
                }
                ChannelDetailsEvent::Close => {
                    if this.details_panel(cx).is_some() {
                        this.in_pane(cx, |p, _| p.right = None);
                    }
                    this.focus_composer(window, cx);
                    cx.notify();
                }
                ChannelDetailsEvent::PopOut => this.pop_out_conversation(window, cx),
                ChannelDetailsEvent::RemoveMember(user) => {
                    let open = this
                        .ready
                        .as_ref()
                        .and_then(|r| r.session.read(cx).selected().cloned());
                    if let Some(c) = open {
                        this.confirm_remove(c, user.clone(), window, cx);
                    }
                }
                ChannelDetailsEvent::ToggleStar
                | ChannelDetailsEvent::LiveCall
                | ChannelDetailsEvent::Files
                | ChannelDetailsEvent::Pins => {
                    let Some(session) = this.ready.as_ref().map(|r| r.session.clone()) else {
                        return;
                    };
                    let Some(c) = session.read(cx).selected().cloned() else {
                        return;
                    };
                    match ev {
                        ChannelDetailsEvent::ToggleStar => {
                            let starred = session.read(cx).is_starred(&c);
                            session.update(cx, |s, cx| s.set_starred(c, !starred, cx));
                        }
                        ChannelDetailsEvent::LiveCall => session.update(cx, |s, cx| {
                            components::LiveCallSource::start_live_call(s, c, cx)
                        }),
                        ChannelDetailsEvent::Files => {
                            this.show_tab(components::ConversationTab::Files, window, cx)
                        }
                        _ => this.toggle_pins(c, window, cx),
                    }
                }
            },
        );
        let focus = panel.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let right = RightPanel::Details(DetailsPane { panel, _sub: sub });
        self.in_pane(cx, |p, _| p.right = Some(right));
        cx.notify();
    }

    /// The open profile panel, if any.
    pub fn profile_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<ProfilePanel<WorkspaceSession>>> {
        match &self.shown(cx).right {
            Some(RightPanel::Profile(p)) => Some(&p.panel),
            _ => None,
        }
    }

    /// Shows the profile the session has open in the right column.
    pub fn open_profile_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        if self.profile_panel(cx).is_none() {
            self.close_right(cx);
            let panel = cx.new(|cx| ProfilePanel::new(session, cx));
            let sub = cx.subscribe_in(
                &panel,
                window,
                |this, _, ev: &ProfilePanelEvent, window, cx| match ev {
                    ProfilePanelEvent::Close => this.close_profile_panel(window, cx),
                    ProfilePanelEvent::EditStatus => {
                        if let Some(s) = this.ready.as_ref().map(|r| r.session.clone()) {
                            this.open_status_dialog(s, window, cx);
                        }
                    }
                    ProfilePanelEvent::EditProfile => {
                        this.open_profile_editor(window, cx);
                    }
                    ProfilePanelEvent::ConfirmRemovePhoto => {
                        this.confirm_remove_photo(window, cx);
                    }
                    ProfilePanelEvent::OpenPicture(image) => {
                        if let Some(s) = this.ready.as_ref().map(|r| r.session.clone()) {
                            open_profile_picture(&s, image, cx);
                        }
                    }
                },
            );
            let right = RightPanel::Profile(ProfilePane { panel, _sub: sub });
            self.in_pane(cx, |p, _| p.right = Some(right));
        }
        if let Some(panel) = self.profile_panel(cx) {
            let focus = panel.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The open group panel, if any.
    pub fn group_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<components::GroupPanel<WorkspaceSession>>> {
        match &self.shown(cx).right {
            Some(RightPanel::Group(p)) => Some(&p.panel),
            _ => None,
        }
    }

    /// Shows user group `id` (already asked for on the session) in the right
    /// column. A group panel already open for another group is replaced
    /// without closing the session's member list, which now belongs to `id`.
    pub fn open_group_panel(
        &mut self,
        id: std::sync::Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        let shown = self
            .group_panel(cx)
            .is_some_and(|p| p.read(cx).group_id() == &id);
        if !shown {
            if self.group_panel(cx).is_some() {
                self.in_pane(cx, |p, _| p.right = None);
            } else {
                self.close_right(cx);
            }
            let panel = cx.new(|cx| components::GroupPanel::new(session, id, cx));
            let sub = cx.subscribe_in(
                &panel,
                window,
                |this, _, ev: &components::GroupPanelEvent, window, cx| match ev {
                    components::GroupPanelEvent::Close => this.close_group_panel(window, cx),
                    components::GroupPanelEvent::ViewProfile(u) => {
                        this.profile_from_people(u.clone(), window, cx)
                    }
                },
            );
            let right = RightPanel::Group(GroupPane { panel, _sub: sub });
            self.in_pane(cx, |p, _| p.right = Some(right));
        }
        if let Some(panel) = self.group_panel(cx) {
            let focus = panel.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    fn close_group_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.group_panel(cx).is_some() {
            self.close_right(cx);
        }
        self.focus_after_panel(window, cx);
        cx.notify();
    }

    /// Where the keyboard goes when a thread or group panel closes: the
    /// People directory it came from, else the composer, else its pane in a
    /// split window, else the window.
    fn focus_after_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let people = self.people_directory(cx).map(|v| v.read(cx).grid_focus());
        match people {
            Some(focus) => window.focus(&focus, cx),
            None if self.composer_shown(cx) => self.focus_composer(window, cx),
            None if self.is_split() && self.aggregate.is_none() => {
                let pane = self.shown(cx).focus.clone();
                window.focus(&pane, cx);
            }
            None => window.focus(&self.focus, cx),
        }
    }

    fn close_profile_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_panel(cx).is_some() {
            self.in_pane(cx, |p, _| p.right = None);
        }
        // The directory the profile came from is still open in the centre.
        if let Some(v) = self.people_directory(cx) {
            let focus = v.read(cx).grid_focus();
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// The open profile editor, if any.
    pub fn profile_editor(&self) -> Option<&Entity<components::ProfileEditor<WorkspaceSession>>> {
        self.profile_editor.as_ref().map(|p| &p.dialog)
    }

    /// Opens the profile editor for the shown workspace (when its provider
    /// edits profiles). One at a time.
    fn open_profile_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        if self.profile_editor.is_some()
            || !components::ProfileSource::can_edit_profile(session.read(cx))
        {
            return;
        }
        let target = session.clone();
        let dialog = cx.new(|cx| components::ProfileEditor::new(session, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            move |this, _, ev: &components::ProfileEditorEvent, window, cx| {
                match ev {
                    // Stays open until the save settles; the editor then
                    // asks to close (or shows the failure).
                    components::ProfileEditorEvent::Save(edit) => {
                        let edit = edit.clone();
                        target.update(cx, |s, cx| {
                            components::ProfileSource::save_profile(s, edit, cx)
                        });
                    }
                    components::ProfileEditorEvent::Cancel => this.close_profile_editor(window, cx),
                }
            },
        );
        let focus = dialog.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.profile_editor = Some(ProfileEditorPane { dialog, _sub: sub });
        cx.notify();
    }

    fn close_profile_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.profile_editor.take().is_none() {
            return;
        }
        // Back to the panel that opened it, else the composer.
        match self.profile_panel(cx).cloned() {
            Some(panel) => {
                let focus = panel.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => self.focus_composer(window, cx),
        }
        cx.notify();
    }

    /// Asks before removing the own photo; the panel then sends the removal.
    fn confirm_remove_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        self.confirm(
            t!(l, "shell-photo-remove-title").into_owned(),
            t!(l, "shell-photo-remove-detail").into_owned(),
            t!(l, "shell-photo-remove-confirm").into_owned(),
            Some(components::icon::IconName::Trash),
            app_confirm::Extras::default(),
            window,
            cx,
            |this, cx| match this.profile_panel(cx).cloned() {
                Some(panel) => panel.update(cx, |p, cx| p.remove_photo_confirmed(cx)),
                None => {
                    if let Some(s) = this.ready.as_ref().map(|r| r.session.clone()) {
                        s.update(cx, |s, cx| components::ProfileSource::remove_photo(s, cx));
                    }
                }
            },
        );
    }

    /// The open status dialog, if any.
    pub fn status_dialog(&self) -> Option<&Entity<StatusDialog>> {
        self.status.as_ref().map(|s| &s.dialog)
    }

    /// `workspace::SetStatus`: the status dialog of the shown workspace.
    pub fn set_status_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        self.open_status_dialog(session, window, cx);
    }

    /// Opens the status dialog for `session` (when its provider keeps statuses).
    fn open_status_dialog(
        &mut self,
        session: Entity<WorkspaceSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !components::ProfileSource::can_set_status(session.read(cx)) {
            return;
        }
        let (current, workspace) = {
            let s = session.read(cx);
            let st = s.state();
            let current = st
                .self_user
                .as_ref()
                .and_then(|u| st.members.get(u))
                .and_then(|m| m.status.clone());
            (current, st.name.to_string())
        };
        let can_pause = components::NotifyControls::can_pause(session.read(cx));
        let dialog = cx.new(move |cx| {
            StatusDialog::new(current.as_ref(), cx)
                .with_workspace(workspace)
                .with_pause(can_pause)
        });
        let target = session;
        let sub = cx.subscribe_in(
            &dialog,
            window,
            move |this, d, ev: &StatusDialogEvent, window, cx| {
                if let StatusDialogEvent::Save(st) = ev {
                    let st = st.clone();
                    // "Until status clears": pause notifications that long.
                    let pause = d.read(cx).pause_minutes(components::now_secs(cx), cx);
                    target.update(cx, |s, cx| {
                        components::ProfileSource::set_status(s, st, cx);
                        if let Some(minutes) = pause {
                            components::NotifyControls::pause(s, minutes, cx);
                        }
                    });
                }
                this.close_status_dialog(window, cx);
            },
        );
        let focus = dialog.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.status = Some(StatusPane { dialog, _sub: sub });
        cx.notify();
    }

    fn close_status_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status.take().is_none() {
            return;
        }
        match self.shown(cx).chat.as_ref() {
            Some(chat) => {
                let focus = chat.composer.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// The entries "Set a status..." and "Set yourself as away/active" for
    /// `session`'s workspace menu, as far as its provider supports them.
    fn profile_extras(
        &self,
        session: &Entity<WorkspaceSession>,
        me: gpui::WeakEntity<Self>,
        cx: &App,
    ) -> Vec<components::MenuExtra> {
        use components::ProfileSource as _;
        let l = i18n::gpui::localizer(cx);
        let s = session.read(cx);
        let mut out = Vec::new();
        if s.can_set_status() {
            let session = session.clone();
            out.push(components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: None,
                after: false,
                shortcut: None,
                label: t!(l, "shell-set-status").into_owned().into(),
                action: std::rc::Rc::new(move |window, cx| {
                    let session = session.clone();
                    me.update(cx, |this, cx| this.open_status_dialog(session, window, cx))
                        .ok();
                }),
            });
        }
        if s.can_set_presence() {
            let away = s.own_presence() == Some(domain::PresenceSetting::Away);
            let label = if away {
                t!(l, "shell-set-active")
            } else {
                t!(l, "shell-set-away")
            };
            let session = session.clone();
            out.push(components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: None,
                after: false,
                shortcut: None,
                label: label.into_owned().into(),
                action: std::rc::Rc::new(move |_, cx| {
                    session.update(cx, |s, cx| {
                        let next = components::next_presence(s.own_presence());
                        components::ProfileSource::set_presence(s, next, cx)
                    })
                }),
            });
        }
        out
    }

    /// Opens a URL: jumps in-app for a recognized link to a signed-in workspace,
    /// otherwise opens it in the browser as today.
    pub fn open_link_url(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let queue_while_starting = self.workspaces.read(cx).is_starting()
            && crate::links::should_queue_while_starting(&url, cx);
        match crate::links::resolve_url(&url, cx) {
            crate::links::ResolvedLink::Jump {
                ws,
                conversation,
                message,
            } => self.navigate(ws, conversation, message, window, cx),
            crate::links::ResolvedLink::OpenThread { ws, root, reply } => {
                self.navigate_thread(ws, root, reply, window, cx)
            }
            crate::links::ResolvedLink::OpenBrowser(u) => {
                if queue_while_starting {
                    self.workspaces.update(cx, |w, cx| w.queue_link(url, cx));
                } else {
                    cx.open_url(&u);
                }
            }
            crate::links::ResolvedLink::Ignored => {
                if queue_while_starting {
                    self.workspaces.update(cx, |w, cx| w.queue_link(url, cx));
                } else {
                    // A provider app link Parla cannot open goes back to the
                    // app that had the scheme before Parla took it.
                    crate::link_handler::LinkHandlers::forward_unhandled(&url, cx);
                }
            }
        }
    }

    /// Something of `ws`, which has no session, was asked for: its window
    /// comes forward, else the focused pane waits for it and says so.
    fn wait_for_workspace(&mut self, ws: WorkspaceKey, cx: &mut Context<Self>) {
        match self.window_for(&ws, cx) {
            Some(h) => Self::forward(h, cx, move |root, _, cx| root.wait_for_workspace(ws, cx)),
            None => self.show_here(&ws, Opening::Conversation, cx),
        }
    }

    /// Shows conversation `c` of workspace `ws` (making that workspace the
    /// active one) and, for a jump, scrolls to `message`.
    pub fn navigate(
        &mut self,
        ws: WorkspaceKey,
        c: ConversationId,
        message: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.workspaces.read(cx).session(&ws) else {
            return self.wait_for_workspace(ws, cx);
        };
        // A pane that shows it takes the focus, in this window or another.
        if !self.focus_pane_showing(&ws, &c, window, cx)
            && let Some(h) = self
                .other_window_showing(&ws, &c, cx)
                .or_else(|| self.window_for(&ws, cx))
        {
            return Self::forward(h, cx, move |root, window, cx| {
                root.navigate(ws, c, message, window, cx)
            });
        }
        if self.workspaces.read(cx).shown_in(self.window_id) != Some(&ws) {
            self.show_here(&ws, Opening::Conversation, cx);
        }
        match message {
            Some(id) => {
                self.pending_reveal = Some((ws, id.clone()));
                session.update(cx, |s, cx| {
                    s.seed_from_store(id.conversation.clone(), cx);
                    s.open_at(id, cx);
                });
            }
            None => {
                self.pending_reveal = None;
                session.update(cx, |s, cx| s.open(c, cx));
            }
        }
        self.apply_pending_reveal(cx);
        cx.notify();
    }

    /// Shows the thread `root` of workspace `ws` and, for a reply permalink,
    /// jumps to the reply in the thread.
    pub fn navigate_thread(
        &mut self,
        ws: WorkspaceKey,
        root: MessageId,
        reply: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.workspaces.read(cx).session(&ws) else {
            return self.wait_for_workspace(ws, cx);
        };
        let here = self.pane_of(&ws, &root.conversation, cx).is_some();
        if !here
            && let Some(h) = self
                .other_window_showing(&ws, &root.conversation, cx)
                .or_else(|| self.window_for(&ws, cx))
        {
            return Self::forward(h, cx, move |view, window, cx| {
                view.navigate_thread(ws, root, reply, window, cx)
            });
        }
        // A pane of this workspace keeps the focus: an empty one takes the
        // thread. From another workspace's, go to the conversation's pane.
        if here && self.workspaces.read(cx).shown_in(self.window_id) != Some(&ws) {
            self.focus_pane_showing(&ws, &root.conversation, window, cx);
        }
        let switching = self.workspaces.read(cx).shown_in(self.window_id) != Some(&ws);
        if switching {
            self.show_here(&ws, Opening::Conversation, cx);
        }
        // Open the conversation first so the workspace view is ready.
        self.pending_reveal = None;
        // In a narrow pane the thread covers it: nothing there is read.
        let pane = (!switching)
            .then(|| self.pane_showing(&session, &root.conversation, cx))
            .flatten()
            .unwrap_or(self.tree.focused());
        self.thread_coming = self.panel_would_cover(pane, window, cx).then_some(pane);
        let covered = self.thread_coming.is_some();
        session.update(cx, |s, cx| {
            let c = root.conversation.clone();
            if covered {
                s.open_covered(c, cx);
            } else {
                s.open(c, cx);
            }
        });
        if switching {
            // The window shows the other workspace once the activation has
            // settled; a panel opened before would go with the old one.
            cx.defer_in(window, move |this, window, cx| {
                this.show_thread(root, reply, window, cx)
            });
        } else {
            // The thread opens beside its conversation, which may be in
            // another pane. An empty pane keeps it (`keep_thread_here`).
            if self.is_split() && matches!(self.shown(cx).content, PaneContent::Filled) {
                self.sync_chat(window, cx);
            }
            self.show_thread(root, reply, window, cx);
        }
        cx.notify();
    }

    /// Opens the thread panel on `root` of the shown workspace, at `reply`.
    fn show_thread(
        &mut self,
        root: MessageId,
        reply: Option<MessageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Opening the thread panel reuses the existing open-thread path.
        let conversation = root.conversation.clone();
        self.open_thread_panel(root, window, cx);
        self.thread_coming = None;
        self.keep_thread_here(&conversation, cx);
        if let Some(reply) = reply
            && let Some(panel) = self.thread_panel(cx).cloned()
        {
            panel.update(cx, |p, cx| p.reveal(reply, cx));
        }
        cx.notify();
    }

    /// Notes the conversation now shown in the history (unless the history
    /// itself is moving there).
    fn record_visit(&mut self, cx: &mut Context<Self>) {
        let (Some(ws), Some(conversation)) = (
            self.workspaces.read(cx).shown_in(self.window_id).cloned(),
            self.ready
                .as_ref()
                .and_then(|r| r.session.read(cx).selected().cloned()),
        ) else {
            return;
        };
        // An empty pane shows nothing yet: the selected one is another pane's.
        if (self.shown(cx).chat.as_ref()).is_none_or(|c| c.conversation != conversation) {
            return;
        }
        if let Some(t) = &self.nav_target {
            // Going back or forward: ignore what is shown on the way there.
            if t.workspace == ws && t.conversation == conversation {
                self.nav_target = None;
            }
            return;
        }
        let message = self
            .pending_reveal
            .clone()
            .filter(|(w, m)| *w == ws && m.conversation == conversation)
            .map(|(_, m)| m);
        let entry = NavEntry {
            workspace: ws,
            conversation,
            message,
        };
        self.nav.note(&entry);
        self.in_pane(cx, |p, _| p.history.step_to(entry));
    }

    /// Whether Back and Forward would do something, for the titlebar buttons
    /// and the menu items: no enabled control that does nothing. Back also
    /// closes a screen.
    fn nav_enabled(&self, cx: &App) -> (bool, bool) {
        let pane = self.shown(cx);
        (
            pane.collection.is_some() || pane.history.can_back_to(self.nav_reachable(cx)),
            pane.history.can_forward_to(self.nav_reachable(cx)),
        )
    }

    /// Whether Back and Forward may land on an entry: its conversation still
    /// exists and no pane shows it, this one included. A skipped entry stays
    /// in the history.
    fn nav_reachable<'a>(&'a self, cx: &'a App) -> impl Fn(&NavEntry) -> bool + 'a {
        let valid = nav_entry_valid(&self.workspaces, cx);
        let sessions = self.pane_sessions(cx);
        let shown = self.workspaces.read(cx).shown_in(self.window_id);
        let here = self.shown(cx).chat.as_ref().map(|c| &c.conversation);
        move |e: &NavEntry| {
            valid(e)
                && !(shown == Some(&e.workspace) && here == Some(&e.conversation))
                && !sessions.iter().any(|s| {
                    s.read(cx).state().workspace == e.workspace
                        && self.pane_showing(s, &e.conversation, cx).is_some()
                })
        }
    }

    /// `workspace::GoBack`.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(true, window, cx);
    }

    /// The sidebar as the user set it, shared by every main window.
    fn committed_sidebar(&self, cx: &App) -> SidebarWidth {
        self.sidebar_model.read(cx).width
    }

    /// Changes the shared sidebar; every window repaints.
    fn edit_sidebar(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut SidebarWidth)) {
        self.sidebar_model.update(cx, |m, cx| {
            f(&mut m.width);
            cx.notify();
        });
    }

    /// The sidebar model with the drag in progress applied: what is on screen.
    fn sidebar_now(&self, cx: &App) -> SidebarWidth {
        let mut now = self.committed_sidebar(cx);
        if let Some(p) = self.sidebar_drag {
            now.end_drag(p);
        }
        now
    }

    /// The side panel takes the panel width, which the user sets.
    fn has_sized_panel(&self, cx: &App) -> bool {
        // A split window draws each panel inside its pane.
        !self.is_split() && self.aggregate.is_none() && self.shown(cx).right.is_some()
    }

    /// What [`SidebarWidth::shown`] keeps free besides the conversation's
    /// `LAYOUT_CENTER_MIN`: the rail, and beside an open panel the panel's
    /// minimum, where the conversation makes do with `LAYOUT_TIMELINE_MIN` so
    /// the edge still moves in a narrow window.
    fn sidebar_reserved(&self, cx: &App) -> gpui::Pixels {
        use themes::metrics as m;
        if self.has_sized_panel(cx) {
            m::layout_rail() + m::LAYOUT_DETAIL_PANEL_MIN
                - (m::LAYOUT_CENTER_MIN - m::LAYOUT_TIMELINE_MIN)
        } else {
            m::layout_rail()
        }
    }

    /// The side panel's width on screen beside a sidebar `sidebar` wide.
    fn panel_shown(&self, viewport: gpui::Pixels, sidebar: gpui::Pixels, cx: &App) -> gpui::Pixels {
        let mut panel = self.sidebar_model.read(cx).panel;
        if let Some(w) = self.panel_drag {
            panel.set(w);
        }
        panel.shown(viewport, themes::metrics::layout_rail() + sidebar)
    }

    /// The centre pane's width on screen: the window's without the rail, the
    /// sidebar and an open side panel.
    fn pane_width(&self, window: &Window, cx: &App) -> gpui::Pixels {
        let viewport = window.viewport_size().width;
        let sidebar = self
            .sidebar_now(cx)
            .shown(viewport, self.sidebar_reserved(cx));
        let panel = if self.has_sized_panel(cx) {
            self.panel_shown(viewport, sidebar, cx)
        } else {
            themes::metrics::SPACE_0
        };
        if self.is_split()
            && let Some(rect) = self.pane_rects(window, cx).get(&self.tree.focused())
        {
            return px(rect.width);
        }
        viewport - themes::metrics::layout_rail() - sidebar - panel
    }

    /// Changes the shared panel width and saves it once.
    fn edit_panel(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut PanelWidth)) {
        self.sidebar_model.update(cx, |m, cx| {
            f(&mut m.panel);
            cx.notify();
        });
        let width = self.sidebar_model.read(cx).panel.user_width();
        crate::window_state::set_panel_width(width.map(f32::from), cx);
        cx.notify();
    }

    /// The pointer is at window x `x` during a drag of the panel's edge.
    fn drag_panel_to(&mut self, x: gpui::Pixels, viewport: gpui::Pixels, cx: &mut Context<Self>) {
        let mut preview = PanelWidth::default();
        preview.set(viewport - (x - self.sidebar_grab));
        // What the window can show, so a release keeps what is on screen.
        let sidebar = self
            .sidebar_now(cx)
            .shown(viewport, self.sidebar_reserved(cx));
        let width = preview.shown(viewport, themes::metrics::layout_rail() + sidebar);
        if self.panel_drag != Some(width) {
            self.panel_drag = Some(width);
            cx.notify();
        }
    }

    fn end_panel_drag(&mut self, cx: &mut Context<Self>) {
        let Some(width) = self.panel_drag.take() else {
            return;
        };
        self.sidebar_grab = themes::metrics::SPACE_0;
        self.edit_panel(cx, |p| p.set(width));
    }

    /// A key, double click or grab on the side panel's handle.
    fn panel_handle_action(
        &mut self,
        action: HandleAction,
        viewport: gpui::Pixels,
        cx: &mut Context<Self>,
    ) {
        if let HandleAction::Grab(g) = action {
            self.sidebar_grab = g;
            return;
        }
        let sidebar = self
            .sidebar_now(cx)
            .shown(viewport, self.sidebar_reserved(cx));
        let shown = self.panel_shown(viewport, sidebar, cx);
        self.edit_panel(cx, |p| match action {
            HandleAction::Reset => p.reset(),
            // Right narrows: the edge is on the panel's left. Steps start
            // from the width on screen.
            HandleAction::Step(n) => {
                p.set(shown);
                p.step(-n);
            }
            HandleAction::Min => p.set(themes::metrics::LAYOUT_DETAIL_PANEL_MIN),
            HandleAction::Max => p.set(themes::metrics::LAYOUT_DETAIL_PANEL_MAX),
            HandleAction::Grab(_) => {}
        });
    }

    /// The sidebar as the user set it (width chosen, closed or not).
    pub fn sidebar_width(&self, cx: &App) -> SidebarWidth {
        self.committed_sidebar(cx)
    }

    /// What the live region last announced: `Some(true)` opened, `Some(false)` closed.
    pub fn sidebar_announcement(&self) -> Option<bool> {
        self.sidebar_announce
    }

    /// Sets the sidebar without saving it (tests).
    #[doc(hidden)]
    pub fn set_sidebar_for_test(&mut self, s: SidebarWidth, cx: &mut Context<Self>) {
        self.edit_sidebar(cx, |w| *w = s);
    }

    /// The preview of the edge drag in progress, if any.
    pub fn sidebar_drag(&self) -> Option<DragPreview> {
        self.sidebar_drag
    }

    /// Writes the sidebar to the window state, once per finished change.
    fn save_sidebar(&self, cx: &mut Context<Self>) {
        crate::window_state::set_sidebar(
            crate::window_state::SavedSidebar {
                width: self.committed_sidebar(cx).user_width().map(f32::from),
                collapsed: self.committed_sidebar(cx).collapsed(),
            },
            cx,
        );
    }

    /// A sidebar change ended: tell screen readers if it closed or opened,
    /// save it once, repaint.
    fn sidebar_changed(&mut self, was_collapsed: bool, cx: &mut Context<Self>) {
        let collapsed = self.committed_sidebar(cx).collapsed();
        if collapsed != was_collapsed {
            self.sidebar_announce = Some(!collapsed);
        }
        self.save_sidebar(cx);
        cx.notify();
    }

    /// The pointer is at window x `x` during an edge drag.
    fn drag_sidebar_to(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let edge = x - self.sidebar_grab;
        let preview = self
            .committed_sidebar(cx)
            .drag_to(edge - themes::metrics::layout_rail());
        if self.sidebar_drag != Some(preview) {
            self.sidebar_drag = Some(preview);
            cx.notify();
        }
    }

    /// The edge drag was released: keep what it previewed.
    fn end_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.sidebar_drag.take() else {
            return;
        };
        self.sidebar_grab = themes::metrics::SPACE_0;
        let was = self.committed_sidebar(cx).collapsed();
        self.edit_sidebar(cx, |s| s.end_drag(preview));
        self.sidebar_changed(was, cx);
    }

    /// The left button went up (anywhere, over an overlay or outside the
    /// window) or the pointer moved with no button held: the drag is over,
    /// in the view and in GPUI, so nothing else follows the pointer.
    fn finish_sidebar_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // GPUI ends the drag itself, after the drop.
        if self.pane_drag.take().is_some() {
            cx.notify();
        }
        let divider = self.divider_press.take().is_some();
        if self.sidebar_drag.is_none() && self.panel_drag.is_none() && !divider {
            return;
        }
        self.end_sidebar_drag(cx);
        self.end_panel_drag(cx);
        if divider {
            cx.notify();
        }
        cx.stop_active_drag(window);
    }

    /// A key, double click or grab on the resize handle. `viewport` is the
    /// window's width, to start a step from the width on screen.
    fn sidebar_handle_action(
        &mut self,
        action: HandleAction,
        viewport: gpui::Pixels,
        cx: &mut Context<Self>,
    ) {
        if let HandleAction::Grab(g) = action {
            self.sidebar_grab = g;
            return;
        }
        let was = self.committed_sidebar(cx).collapsed();
        let reserved = self.sidebar_reserved(cx);
        let reopens = matches!(action, HandleAction::Reset | HandleAction::Max)
            || matches!(action, HandleAction::Step(n) if n > 0);
        if was && !reopens {
            return;
        }
        self.edit_sidebar(cx, |s| match action {
            // Closed: back at the default width.
            HandleAction::Reset => {
                s.reset();
                s.reopen();
            }
            _ if was => s.reopen(),
            // A window that limits the width: the step starts from what shows.
            HandleAction::Step(n) => {
                s.commit_shown(s.shown(viewport, reserved));
                s.step(n);
            }
            HandleAction::Min => s.step(-i32::MAX / 64),
            HandleAction::Max => s.step(i32::MAX / 64),
            HandleAction::Grab(_) => {}
        });
        self.sidebar_changed(was, cx);
    }

    /// `workspace::ToggleSidebar`: closes the sidebar, or reopens it at the
    /// width the user last chose.
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        let was = self.committed_sidebar(cx).collapsed();
        self.edit_sidebar(cx, |s| s.toggle());
        self.sidebar_changed(was, cx);
    }

    /// `workspace::GoForward`.
    pub fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step_history(false, window, cx);
    }

    fn step_history(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Back from a centre view closes it and keeps the conversation under it.
        if back && self.shown(cx).collection.is_some() {
            self.close_collection(window, cx);
            return;
        }
        let mut history = self.in_pane(cx, |p, _| std::mem::take(&mut p.history));
        let valid = self.nav_reachable(cx);
        let entry = if back {
            history.back(valid)
        } else {
            history.forward(valid)
        };
        self.in_pane(cx, |p, _| p.history = history);
        let Some(e) = entry else { return };
        let showing = self.workspaces.read(cx).shown_in(self.window_id) == Some(&e.workspace)
            && self
                .ready
                .as_ref()
                .is_some_and(|r| r.session.read(cx).selected() == Some(&e.conversation));
        self.nav_target = (!showing).then(|| e.clone());
        self.navigate(e.workspace, e.conversation, e.message, window, cx);
    }

    /// `workspace::QuickSwitch`: opens the switcher over the window (closes it when open).
    pub fn open_quick_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_switcher(components::SwitchScope::All, window, cx);
    }

    /// Opens the switcher for `scope` (closes it when open): everything, a
    /// compose target, channels or people.
    pub fn open_switcher(
        &mut self,
        scope: components::SwitchScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.switcher.is_some() {
            self.close_quick_switcher(window, cx);
            return;
        }
        // The focused pane may wait for its workspace while others run.
        let w = self.workspaces.read(cx);
        if !w.accounts().iter().any(|a| w.session(&a.key).is_some()) {
            return;
        }
        let items = self.scoped_switch_items(scope, cx);
        let recent = self.nav.recent();
        let root = cx.entity().downgrade();
        let mut delegate = SwitchDelegate::new(items, recent)
            .with_scope(scope)
            .with_split();
        let shown = self.workspaces.read(cx).shown_in(self.window_id).cloned();
        let searches = scope == components::SwitchScope::All && self.ready.is_some();
        if let Some(ws) = shown.filter(|_| searches) {
            delegate = delegate.with_search_row(ws);
        }
        let delegate = delegate.with_paste_handler(Rc::new(
            move |text: String, window: &mut Window, cx: &mut App| {
                let Some(trimmed) = crate::links::lone_pasted_link(&text) else {
                    return components::PasteOutcome::Insert;
                };
                let resolved = crate::links::resolve_url(trimmed, cx);
                match resolved {
                    crate::links::ResolvedLink::Jump { .. }
                    | crate::links::ResolvedLink::OpenThread { .. }
                    | crate::links::ResolvedLink::OpenBrowser(_) => {
                        root.update(cx, |root, cx| {
                            root.open_link_url(trimmed.to_string(), window, cx)
                        })
                        .ok();
                        components::PasteOutcome::Close
                    }
                    crate::links::ResolvedLink::Ignored => components::PasteOutcome::Insert,
                }
            },
        ));
        let picker = cx.new(|cx| components::QuickSwitcher::new(delegate, cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            |this, picker, ev: &PickerEvent, window, cx| {
                let chosen = match ev {
                    PickerEvent::Confirmed(_) => picker.read(cx).delegate().chosen().cloned(),
                    PickerEvent::Dismissed => None,
                };
                let scope = picker.read(cx).delegate().scope();
                // A channel the browse found is held before it opens.
                let found = chosen.as_ref().and_then(|item| match &item.target {
                    SwitchTarget::Conversation(c) if !item.joined => this
                        .switcher
                        .as_ref()
                        .and_then(|p| p.found.iter().find(|f| &f.id == c).cloned())
                        .map(|f| (item.workspace.clone(), f)),
                    _ => None,
                });
                // An empty pane takes the pick itself.
                let split = picker.read(cx).delegate().in_split()
                    && !this.shown(cx).is_empty()
                    && chosen.as_ref().is_some_and(|i| this.opens_a_pane(i, cx));
                // Refused: the switcher stays, to take the pick here.
                if split && !this.can_split(Axis::Row, window, cx) {
                    return;
                }
                this.close_quick_switcher(window, cx);
                if split {
                    this.add_pane(Axis::Row, window, cx);
                }
                if let Some((ws, f)) = found
                    && let Some(session) = this.workspaces.read(cx).session(&ws)
                {
                    session.update(cx, |s, cx| s.preview(f, cx));
                }
                if let Some(item) = chosen {
                    let target = item.target.clone();
                    this.pick_scoped(item, scope, window, cx);
                    // A new direct message fills the pane once it opens.
                    if split
                        && let SwitchTarget::Person(u) = target
                        && let Some((_, p, _, pane)) = this.pending_dms.last_mut()
                        && *p == u
                    {
                        *pane = Some(this.tree.focused());
                    }
                }
            },
        );
        let focus = picker.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        // Typed text also asks the provider for channels the user is not in
        // and for people this device does not hold.
        let caps = self
            .ready
            .as_ref()
            .map(|r| r.session.read(cx).state().caps.clone())
            .unwrap_or_default();
        let browse = scope != components::SwitchScope::People && caps.channel_admin;
        let people = scope != components::SwitchScope::Channels && caps.search;
        let observe = (browse || people).then(|| cx.observe(&picker, Self::switcher_changed));
        // ">" first hands over to the command palette with the rest typed.
        let commands = cx.observe_in(&picker, window, |this, picker, window, cx| {
            let Some(rest) = picker
                .read(cx)
                .query()
                .strip_prefix('>')
                .map(str::to_string)
            else {
                return;
            };
            this.close_quick_switcher(window, cx);
            this.open_command_palette(window, cx);
            if let Some(p) = this.command_palette.as_ref().map(|p| p.picker.clone()) {
                p.update(cx, |p, cx| p.set_query(rest.trim_start(), cx));
            }
        });
        self.switcher = Some(SwitcherPane {
            picker,
            found: Vec::new(),
            query: String::new(),
            pending: None,
            browse,
            people,
            loading: Vec::new(),
            _sub: sub,
            _observe: observe,
            _commands: commands,
        });
        cx.notify();
    }

    /// The switcher's text changed: once the typing settles, ask the provider
    /// for the channels and people it names.
    fn switcher_changed(
        &mut self,
        picker: Entity<components::QuickSwitcher>,
        cx: &mut Context<Self>,
    ) {
        let q = picker.read(cx).query().trim().to_string();
        let Some(p) = self.switcher.as_mut() else {
            return;
        };
        if p.query == q {
            return;
        }
        p.query = q.clone();
        p.pending = None;
        for a in p.loading.drain(..) {
            a.abort();
        }
        if q.is_empty() {
            p.found.clear();
            picker.update(cx, |p, cx| {
                p.update_delegate(cx, |d| d.set_found(Vec::new()))
            });
            return;
        }
        p.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(components::BROWSE_DEBOUNCE)
                .await;
            this.update(cx, |this, cx| {
                let Some(p) = this.switcher.as_mut() else {
                    return;
                };
                p.pending = None;
                let (browse, people) = (p.browse, p.people);
                if people {
                    this.find_switcher_people(q.clone(), cx);
                }
                // "@" asks for people only.
                if browse && !q.starts_with('@') {
                    this.browse_switcher(q, cx);
                }
            })
            .ok();
        }));
    }

    fn browse_switcher(&mut self, q: String, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let root = cx.entity().downgrade();
        let asked = q.clone();
        let abort = session.update(cx, |s, cx| {
            s.browse_channels(q, None, false, cx, move |s, r, cx| {
                let Ok(page) = r else { return };
                // Public channels the user is not in; the rest are listed.
                let found: Vec<domain::Conversation> = page
                    .items
                    .into_iter()
                    .filter(|c| {
                        c.kind == domain::ConversationKind::Channel
                            && !c.is_archived
                            && !s
                                .state()
                                .conversations
                                .get(&c.id)
                                .is_some_and(|k| k.is_member)
                    })
                    .collect();
                let ws = s.state().workspace.clone();
                root.update(cx, |this, cx| this.switcher_found(ws, asked, found, cx))
                    .ok();
            })
        });
        if let Some(p) = self.switcher.as_mut() {
            p.loading.push(abort);
        }
    }

    fn find_switcher_people(&mut self, q: String, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        let name = q.trim_start_matches('@').trim().to_string();
        if name.is_empty() {
            return;
        }
        let root = cx.entity().downgrade();
        let abort = session.update(cx, |s, cx| {
            s.find_people(name, cx, move |s, found, cx| {
                let state = s.state();
                let l = i18n::gpui::localizer(cx);
                let clock = cx.global::<SettingsStore>().current().messages.clock;
                let now = components::now(cx);
                let items = found.map(|found| {
                    found
                        .iter()
                        .filter_map(|m| {
                            let mut item = components::person_item(
                                m,
                                state,
                                Default::default(),
                                now,
                                clock,
                                &l,
                            )?;
                            // Someone with a direct message opens it.
                            if let Some(dm) = state.conversations.values().find(|c| {
                                c.kind == domain::ConversationKind::Direct
                                    && !c.is_archived
                                    && c.peer.as_ref() == Some(&m.id)
                            }) {
                                item.target = SwitchTarget::Conversation(dm.id.clone());
                                item.kind = components::SwitchKind::Direct;
                            }
                            Some(item)
                        })
                        .collect::<Vec<_>>()
                });
                let ws = state.workspace.clone();
                root.update(cx, |this, cx| {
                    this.switcher_found_people(&ws, &q, items, cx)
                })
                .ok();
            })
        });
        if let (Some(p), Some(abort)) = (self.switcher.as_mut(), abort) {
            p.loading.push(abort);
        }
    }

    fn switcher_found_people(
        &mut self,
        ws: &WorkspaceKey,
        asked: &str,
        mut found: Option<Vec<SwitchItem>>,
        cx: &mut Context<Self>,
    ) {
        let name = self.switcher_workspace_name(ws, cx);
        // An answer for older text is dropped.
        let Some(p) = self.switcher.as_ref().filter(|p| p.query == asked) else {
            return;
        };
        for it in found.iter_mut().flatten() {
            it.workspace_name = name.clone();
        }
        p.picker.clone().update(cx, |p, cx| {
            p.update_delegate(cx, |d| d.set_found_people(asked, found))
        });
    }

    /// The workspace a switcher row names: only when several are signed in.
    fn switcher_workspace_name(&self, ws: &WorkspaceKey, cx: &App) -> gpui::SharedString {
        let w = self.workspaces.read(cx);
        w.accounts()
            .iter()
            .find(|a| a.key == *ws && w.accounts().len() > 1)
            .map(|a| a.name.to_string().into())
            .unwrap_or_default()
    }

    fn switcher_found(
        &mut self,
        ws: WorkspaceKey,
        asked: String,
        found: Vec<domain::Conversation>,
        cx: &mut Context<Self>,
    ) {
        let name = self.switcher_workspace_name(&ws, cx);
        let Some(p) = self.switcher.as_mut().filter(|p| p.query == asked) else {
            return;
        };
        let items = found
            .iter()
            .map(|c| SwitchItem {
                workspace: ws.clone(),
                target: SwitchTarget::Conversation(c.id.clone()),
                label: c.name.to_string().into(),
                workspace_name: name.clone(),
                unread: false,
                mentions: 0,
                joined: false,
                kind: components::SwitchKind::Channel,
                initials: gpui::SharedString::default(),
                avatar: None,
                presence: None,
                context: None,
                group: components::SwitchGroup::default(),
                meta: gpui::SharedString::default(),
                highlights: Vec::new(),
                keywords: gpui::SharedString::default(),
            })
            .collect();
        p.found = found;
        let picker = p.picker.clone();
        picker.update(cx, |p, cx| p.update_delegate(cx, |d| d.set_found(items)));
    }

    fn close_quick_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.switcher.take() else {
            return;
        };
        // The requests on their way have no switcher to answer any more.
        for a in p.loading {
            a.abort();
        }
        if self.shown(cx).collection.is_some() {
            self.focus_collection(window, cx);
        } else {
            match self.shown(cx).chat.as_ref() {
                Some(chat) => {
                    let focus = chat.composer.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
                None if self.shown(cx).content.waiting().is_some()
                    || (self.is_split() && self.shown(cx).waiting.is_some()) =>
                {
                    let focus = self.shown(cx).focus.clone();
                    window.focus(&focus, cx);
                }
                None => window.focus(&self.focus, cx),
            }
        }
        cx.notify();
    }

    /// Actions that only work in a focused pane (text editing, pickers, composer
    /// formatting) are not listed in the palette. Kept explicit so the a11y test
    /// can enforce the same rule.
    const PALETTE_EXCLUDED: &'static [&'static str] = &[
        // Composer formatting keys: only meaningful in the composer.
        "composer::Bold",
        "composer::Italic",
        "composer::Underline",
        "composer::Strike",
        "composer::Code",
        "composer::CodeBlock",
        "composer::Quote",
        "composer::BulletList",
        "composer::NumberedList",
        "composer::Link",
    ];

    fn is_excluded_palette_action(name: &str) -> bool {
        // Only a pop-out moves back, and it has no palette.
        if name == "window::MoveToMainWindow" {
            return true;
        }
        // Framework/internal actions not owned by Parla.
        if name.starts_with("zed::") || name.starts_with("editor::") || name.starts_with("buffer::")
        {
            return true;
        }
        // Text input and picker actions are internal to their widgets.
        if name.starts_with("text_input::")
            || name.starts_with("picker::")
            || name.starts_with("gif_picker::")
        {
            return true;
        }
        // GPUI Base primitives' own actions (registered by `gpui_base::init`).
        if name.starts_with("grid_layout::")
            || name.starts_with("input::")
            || name.starts_with("number_input::")
            || name.starts_with("root::")
            || name.starts_with("ui::")
        {
            return true;
        }
        crate::actions::unsupported_here(name, cfg!(target_os = "macos"))
            || Self::PALETTE_EXCLUDED.contains(&name)
    }

    /// Builds the command palette's items from the actions Parla knows about.
    pub fn command_palette_items(window: &Window, cx: &mut App) -> Vec<CommandItem> {
        let l = i18n::gpui::localizer(cx);
        let os = cx.platform_info().os;
        let mut items: Vec<CommandItem> = cx
            .all_action_names()
            .iter()
            .filter(|name| !Self::is_excluded_palette_action(name))
            .filter_map(|name| {
                let title = match crate::actions::title(&l, name) {
                    Some(t) => t,
                    None => {
                        // An action without a title must not be dropped silently.
                        crate::log::warn(&format!("palette action has no localized title: {name}"));
                        return None;
                    }
                };
                let binding = cx
                    .build_action(name, None)
                    .ok()
                    .and_then(|action| {
                        window
                            .bindings_for_action(&*action)
                            .into_iter()
                            .next()
                            .map(|b| {
                                b.keystrokes()
                                    .iter()
                                    .map(|k| k.unparse(os))
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            })
                    })
                    .map(gpui::SharedString::from);
                Some(CommandItem {
                    name: name.to_string().into(),
                    title: title.into(),
                    binding,
                })
            })
            .collect();
        items.sort_by(|a, b| a.title.cmp(&b.title).then(a.name.cmp(&b.name)));
        items
    }

    /// `app::CommandPalette`: opens the palette (closes it when open).
    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        let previous_focus = window.focused(cx);
        let mut items = Self::command_palette_items(window, cx);
        items.extend(self.app_shortcut_items(cx));
        items.sort_by(|a, b| a.title.cmp(&b.title).then(a.name.cmp(&b.name)));
        let picker = cx.new(|cx| CommandPalette::new(CommandDelegate::new(items), cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            |this, picker, ev: &PickerEvent, window, cx| {
                let chosen = match ev {
                    PickerEvent::Confirmed(_) => picker
                        .read(cx)
                        .delegate()
                        .chosen()
                        .map(|c| c.name.to_string()),
                    PickerEvent::Dismissed => None,
                };
                let prev = this.close_command_palette(window, cx);
                if let Some(name) = chosen {
                    if let Some(h) = prev {
                        window.focus(&h, cx);
                    }
                    if this.run_app_shortcut(&name, cx) {
                        return;
                    }
                    if let Ok(action) = cx.build_action(&name, None) {
                        window.dispatch_action(action, cx);
                    }
                }
            },
        );
        let focus = picker.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.command_palette = Some(CommandPalettePane {
            picker,
            previous_focus,
            _sub: sub,
        });
        cx.notify();
    }

    /// `app::OpenKeyboardShortcuts`: opens the shortcuts sheet over the
    /// window (closes it when open), built from the live keymap.
    pub fn open_shortcuts_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use components::shortcuts_sheet::{ShortcutsSheet, ShortcutsSheetEvent};
        if self.shortcuts_sheet.is_some() {
            self.close_shortcuts_sheet(window, cx);
            return;
        }
        let previous_focus = window.focused(cx);
        let mac = cfg!(target_os = "macos");
        let rows = crate::shortcuts::current(cx);
        let l = i18n::gpui::localizer(cx);
        let groups = crate::shortcuts::sheet_groups(&l, &rows, mac);
        let open = rows
            .iter()
            .find(|r| r.action == "app::OpenKeyboardShortcuts")
            .and_then(|r| r.keystrokes.clone())
            .unwrap_or_default();
        let sheet = cx.new(|cx| ShortcutsSheet::new(groups, &open, mac, cx));
        let sub = cx.subscribe_in(
            &sheet,
            window,
            |this, _, ev: &ShortcutsSheetEvent, window, cx| {
                this.close_shortcuts_sheet(window, cx);
                if *ev == ShortcutsSheetEvent::EditKeymap {
                    crate::app_state::open_settings_page(cx, crate::settings_window::Page::Keymap);
                }
            },
        );
        let focus = sheet.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.shortcuts_sheet = Some(ShortcutsSheetPane {
            sheet,
            previous_focus,
            _sub: sub,
        });
        cx.notify();
    }

    fn close_shortcuts_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.shortcuts_sheet.take() else {
            return;
        };
        match pane.previous_focus {
            Some(h) => window.focus(&h, cx),
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// Closes the command palette and returns the focus that was active before it opened.
    fn close_command_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::FocusHandle> {
        let pane = self.command_palette.take()?;
        // A dismiss (no dispatch) restores focus like the quick switcher.
        if window.focused(cx).as_ref() == Some(&pane.picker.read(cx).focus_handle(cx)) {
            match pane.previous_focus.clone() {
                Some(h) => window.focus(&h, cx),
                None => match self.shown(cx).chat.as_ref() {
                    Some(chat) => {
                        let focus = chat.composer.read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                    }
                    None => window.focus(&self.focus, cx),
                },
            }
        }
        cx.notify();
        pane.previous_focus
    }

    /// Opens the notification menu at `at` for `kind` of `session`; one menu at a time.
    fn open_menu(
        &mut self,
        session: Entity<WorkspaceSession>,
        kind: components::MenuKind,
        extra: Vec<components::MenuExtra>,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| components::NotifyMenu::new(session, kind, extra, window, cx));
        let sub = cx.subscribe_in(
            &menu,
            window,
            |this, _, _: &gpui::DismissEvent, window, cx| this.close_menu(window, cx),
        );
        self.menu = Some(MenuPane {
            menu,
            at,
            button: None,
            _sub: sub,
        });
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.menu.take() else {
            return;
        };
        // An entry that moved the keyboard elsewhere (an admin dialog, the
        // sidebar's New section field) keeps it there.
        let moved = window.focused(cx).is_some()
            && !pane.menu.focus_handle(cx).contains_focused(window, cx);
        if self.admin.is_some() || moved {
            cx.notify();
            return;
        }
        match self.shown(cx).chat.as_ref() {
            Some(chat) => {
                let focus = chat.composer.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            None => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    /// Right click on a rail badge: pause notifications and remove the workspace.
    fn open_workspace_menu(
        &mut self,
        key: WorkspaceKey,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.workspaces.read(cx).session(&key) else {
            // Not running (signed out): only removing it is possible.
            self.remove_workspace_key(key, window, cx);
            return;
        };
        let me = cx.entity().downgrade();
        let l = i18n::gpui::localizer(cx);
        let mut extras = self.profile_extras(&session, me.clone(), cx);
        // A workspace no window shows can open in a main window of its own.
        if self.workspaces.read(cx).window_showing(&key).is_none() {
            let k = key.clone();
            extras.push(
                components::MenuExtra::new(
                    t!(l, "shell-open-in-new-window").into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        let k = k.clone();
                        cx.defer(move |cx| {
                            crate::main_window::open_new(Some(k), cx);
                        });
                    }),
                )
                .icon(components::IconName::External),
            );
        }
        let remove = components::MenuExtra {
            danger: false,
            divider_before: false,
            submenu: Vec::new(),
            icon: None,
            after: false,
            shortcut: None,
            label: t!(l, "shell-remove-confirm").into_owned().into(),
            action: std::rc::Rc::new(move |window, cx| {
                let key = key.clone();
                me.update(cx, |this, cx| this.remove_workspace_key(key, window, cx))
                    .ok();
            }),
        };
        self.open_menu(
            session,
            components::MenuKind::Workspace,
            {
                extras.push(remove);
                extras
            },
            at,
            window,
            cx,
        );
    }

    /// The sidebar's workspace name: the workspace's own menu (status,
    /// presence, pause, remove) plus switching, settings and sign out.
    fn open_sidebar_workspace_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.workspaces.read(cx).shown_in(self.window_id).cloned() else {
            return;
        };
        let Some(session) = self.workspaces.read(cx).session(&key) else {
            return;
        };
        let me = cx.entity().downgrade();
        let l = i18n::gpui::localizer(cx);
        let mut extras = self.profile_extras(&session, me.clone(), cx);
        // The other workspaces, to switch to.
        for a in self
            .workspaces
            .read(cx)
            .accounts()
            .iter()
            .filter(|a| a.key != key)
        {
            let (w, other, id) = (self.workspaces.clone(), a.key.clone(), self.window_id);
            extras.push(components::MenuExtra::new(
                t!(l, "shell-switch-to", workspace = a.name.to_string()).into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    w.update(cx, |w, cx| w.activate_in(Some(id), &other, cx))
                }),
            ));
        }
        // The sidebar's own popover (show Unreads, sort, density, organise).
        if let Some(sidebar) = self.ready.as_ref().map(|r| r.sidebar.clone()) {
            let organise = sidebar.clone();
            extras.push(
                components::MenuExtra::new(
                    t!(l, "menu-sidebar-settings").into_owned(),
                    std::rc::Rc::new(move |window, cx| {
                        sidebar.update(cx, |v, cx| v.open_settings(at, window, cx))
                    }),
                )
                .icon(components::IconName::Sidebar),
            );
            extras.push(
                components::MenuExtra::new(
                    t!(l, "menu-organise-sidebar").into_owned(),
                    std::rc::Rc::new(move |window, cx| {
                        organise.update(cx, |v, cx| v.set_organising(true, window, cx))
                    }),
                )
                .icon(components::IconName::Layers),
            );
        }
        extras.push(
            components::MenuExtra::new(
                t!(l, "menu-settings").into_owned(),
                std::rc::Rc::new(|_, cx| crate::app_state::open_settings(cx)),
            )
            .icon(components::IconName::Sliders),
        );
        let out = me.clone();
        extras.push(
            components::MenuExtra::new(
                t!(l, "action-auth-sign-out").into_owned(),
                std::rc::Rc::new(move |window, cx| {
                    out.update(cx, |this, cx| this.sign_out(window, cx)).ok();
                }),
            )
            .icon(components::IconName::Logout),
        );
        self.open_menu(
            session,
            components::MenuKind::Workspace,
            extras,
            at,
            window,
            cx,
        );
    }

    fn pop_out_conversation(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ws), Some(c)) = (self.account.clone(), self.shown_conversation(cx).cloned())
        else {
            return;
        };
        crate::popout::open_conversation(ws, c, cx);
    }

    fn pop_out_thread(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let (Some(ws), Some(root)) = (
            self.account.clone(),
            self.thread_panel(cx).map(|p| p.read(cx).root().clone()),
        ) else {
            return;
        };
        crate::popout::open_thread(ws, root.conversation, root.ts, cx);
    }

    /// The notification controls (level and mute) of a conversation.
    fn open_notify_controls(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        // "All notification settings...": calls the open function directly (a
        // dispatched action from a click cannot reach the window).
        let extra = notify_settings_extra(cx);
        self.open_menu(
            session,
            components::MenuKind::Conversation(c),
            extra,
            at,
            window,
            cx,
        );
    }

    /// The header's More menu: the conversation's actions (details, pop out).
    fn open_conversation_actions(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((session, ws)) = self
            .ready
            .as_ref()
            .map(|r| r.session.clone())
            .zip(self.account.clone())
        else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let root = cx.entity().downgrade();
        let details_open = matches!(self.shown(cx).right, Some(RightPanel::Details(_)));
        let details_label = if details_open {
            t!(l, "shell-hide-details")
        } else {
            t!(l, "shell-show-details")
        }
        .into_owned()
        .into();
        let c_for_open = c.clone();
        let mut extra = vec![
            components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: None,
                after: false,
                shortcut: None,
                label: details_label,
                action: std::rc::Rc::new(move |window, cx| {
                    root.update(cx, |this, cx| this.toggle_details(window, cx))
                        .ok();
                }),
            },
            components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: None,
                after: false,
                shortcut: None,
                label: t!(l, "shell-pop-out").into_owned().into(),
                action: std::rc::Rc::new(move |_, cx| {
                    crate::popout::open_conversation(ws.clone(), c_for_open.clone(), cx);
                }),
            },
        ];
        // A direct message has no tab row (board DirectMessages): its Files
        // view is reached from this menu instead.
        let no_tabs = session
            .read(cx)
            .state()
            .conversations
            .get(&c)
            .is_some_and(|conv| !components::header::has_tabs(conv));
        if no_tabs {
            // Only Messages and Files exist here (a canvas needs the tab row).
            let (label, tab) = if self.conversation_tab(cx) != components::ConversationTab::Messages
            {
                (
                    i18n::gpui::localizer(cx)
                        .format("components", "header-tab-messages", None)
                        .into_owned(),
                    components::ConversationTab::Messages,
                )
            } else {
                (
                    i18n::gpui::localizer(cx)
                        .format("components", "header-tab-files", None)
                        .into_owned(),
                    components::ConversationTab::Files,
                )
            };
            let files_root = cx.entity().downgrade();
            extra.push(components::MenuExtra {
                danger: false,
                divider_before: false,
                submenu: Vec::new(),
                icon: Some(components::IconName::Layers),
                after: false,
                shortcut: None,
                label: label.into(),
                action: std::rc::Rc::new(move |window, cx| {
                    files_root
                        .update(cx, |this, cx| this.show_tab(tab, window, cx))
                        .ok();
                }),
            });
        }
        extra.extend(self.dropped_actions(&session, &c, cx));
        self.open_menu(
            session,
            components::MenuKind::Actions(c),
            extra,
            at,
            window,
            cx,
        );
    }

    /// More's entries for the buttons the narrow header of `c` left out.
    fn dropped_actions(
        &self,
        session: &Entity<WorkspaceSession>,
        c: &ConversationId,
        cx: &mut Context<Self>,
    ) -> Vec<components::MenuExtra> {
        let dropped = self.header_dropped.get();
        let l = i18n::gpui::localizer(cx);
        let Some(conv) = session.read(cx).state().conversations.get(c).cloned() else {
            return Vec::new();
        };
        let mut extra = Vec::new();
        if dropped.star {
            let starred = session.read(cx).is_starred(c);
            let channel = components::NotifyControls::is_channel(session.read(cx), c);
            let (id, s) = (c.clone(), session.clone());
            extra.push(
                components::MenuExtra::new(
                    match (starred, channel) {
                        (true, true) => t!(l, "menu-unstar-channel"),
                        (true, false) => t!(l, "menu-unstar"),
                        (false, true) => t!(l, "menu-star-channel"),
                        (false, false) => t!(l, "menu-star"),
                    }
                    .into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        s.update(cx, |s, cx| s.set_starred(id.clone(), !starred, cx));
                    }),
                )
                .icon(components::IconName::Star),
            );
        }
        if let Some(count) = conv.member_count.filter(|_| dropped.members) {
            let root = cx.entity().downgrade();
            let mut args = i18n::FluentArgs::new();
            args.set("count", count);
            extra.push(
                components::MenuExtra::new(
                    l.format("components", "header-members", Some(&args))
                        .into_owned(),
                    std::rc::Rc::new(move |window, cx| {
                        root.update(cx, |this, cx| {
                            this.show_details(components::DetailsTab::Members, window, cx)
                        })
                        .ok();
                    }),
                )
                .icon(components::IconName::User),
            );
        }
        if dropped.live_call {
            let join = header_live_call(session);
            let id = c.clone();
            let label = if session.read(cx).state().live_calls.contains_key(c) {
                "header-join-live-call"
            } else {
                "header-live-call"
            };
            extra.push(
                components::MenuExtra::new(
                    l.format("components", label, None).into_owned(),
                    std::rc::Rc::new(move |window, cx| join(&id, window, cx)),
                )
                .icon(components::IconName::Phone),
            );
        }
        if let Some(peer) = conv.peer.filter(|_| dropped.profile) {
            let s = session.clone();
            extra.push(
                components::MenuExtra::new(
                    l.format("components", "header-profile", None).into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        let peer = peer.clone();
                        s.update(cx, |s, cx| {
                            components::TimelineSource::open_profile(s, peer, cx)
                        });
                    }),
                )
                .icon(components::IconName::User),
            );
        }
        extra
    }

    /// The shared menu is open and toggling button `b` opened it.
    fn menu_opened_by(&self, b: MenuButton) -> bool {
        self.menu.as_ref().is_some_and(|m| m.button == Some(b))
    }

    /// A press on toggling button `b`: `open` opens its menu, unless this
    /// press has just closed that menu from outside.
    fn press_menu_button(
        &mut self,
        b: MenuButton,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        if self.menu_just_closed.take(&b) {
            return;
        }
        let before = self.menu.as_ref().map(|m| m.menu.entity_id());
        open(self, window, cx);
        if let Some(m) = self
            .menu
            .as_mut()
            .filter(|m| Some(m.menu.entity_id()) != before)
        {
            m.button = Some(b);
        }
    }

    /// The header's title (the name and chevron): opens the title menu, or
    /// closes it when it is open, also when the press on the title has just
    /// closed it from outside.
    fn toggle_title_menu(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.menu_just_closed.take(&MenuButton::Title) {
            return;
        }
        if self.menu_opened_by(MenuButton::Title) {
            self.close_menu(window, cx);
            return;
        }
        self.open_title_menu(c, at, window, cx);
    }

    /// The title menu (board ChannelMenus, "Conversation menu"): the
    /// conversation's existing actions, each running the handler of its
    /// button or row menu entry. A channel: details, star, notifications,
    /// mute, copy link, pop out and (with channel admin) leave. A direct
    /// message: the peer's profile, mute, copy link and pop out; a group its
    /// details instead of a profile. Copy link only when the provider links
    /// conversations.
    fn open_title_menu(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((session, ws)) = self
            .ready
            .as_ref()
            .map(|r| r.session.clone())
            .zip(self.account.clone())
        else {
            return;
        };
        let Some(conv) = session.read(cx).state().conversations.get(&c).cloned() else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let os = cx.platform_info().os;
        let channel = matches!(
            conv.kind,
            domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
        );
        let direct = conv.kind == domain::ConversationKind::Direct;
        let mut extra = Vec::new();
        match conv.peer.clone().filter(|_| direct) {
            Some(peer) => {
                let s_profile = session.clone();
                extra.push(
                    components::MenuExtra::new(
                        l.format("components", "header-profile", None).into_owned(),
                        std::rc::Rc::new(move |_, cx| {
                            let peer = peer.clone();
                            s_profile.update(cx, |s, cx| {
                                components::TimelineSource::open_profile(s, peer, cx)
                            });
                        }),
                    )
                    .icon(components::IconName::User),
                );
            }
            None if !direct => {
                let root = cx.entity().downgrade();
                extra.push(
                    components::MenuExtra::new(
                        if channel {
                            t!(l, "menu-view-channel-details")
                        } else {
                            t!(l, "menu-view-details")
                        }
                        .into_owned(),
                        std::rc::Rc::new(move |window, cx| {
                            root.update(cx, |this, cx| {
                                this.show_details(components::DetailsTab::About, window, cx)
                            })
                            .ok();
                        }),
                    )
                    .icon(components::IconName::Info),
                );
            }
            None => {}
        }
        if channel {
            let starred = session.read(cx).is_starred(&c);
            let (c_star, s_star) = (c.clone(), session.clone());
            extra.push(
                components::MenuExtra::new(
                    if starred {
                        t!(l, "menu-unstar-channel")
                    } else {
                        t!(l, "menu-star-channel")
                    }
                    .into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        s_star.update(cx, |s, cx| s.set_starred(c_star.clone(), !starred, cx));
                    }),
                )
                .icon(components::IconName::Star),
            );
        }
        if let Some(url) = session.read(cx).conversation_web_url(&c) {
            extra.push(
                components::MenuExtra::new(
                    t!(l, "menu-copy-link").into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        components::Toasts::copy_link(url.clone(), cx);
                    }),
                )
                .icon(components::IconName::Copy)
                .after_notifications(),
            );
        }
        let collapsed = session.read(cx).previews_collapsed(&c);
        let (c_previews, s_previews) = (c.clone(), session.clone());
        extra.push(
            components::MenuExtra::new(
                if collapsed {
                    t!(l, "menu-expand-previews")
                } else {
                    t!(l, "menu-collapse-previews")
                }
                .into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    s_previews.update(cx, |s, cx| {
                        s.set_previews_collapsed(c_previews.clone(), !collapsed, cx)
                    });
                }),
            )
            .icon(if collapsed {
                components::IconName::Eye
            } else {
                components::IconName::EyeOff
            })
            .after_notifications(),
        );
        // Only a binding the keymap really has is shown.
        let pop_out_key = window
            .bindings_for_action(&PopOutConversation)
            .into_iter()
            .next()
            .map(|b| {
                let keys: Vec<String> = b.keystrokes().iter().map(|k| k.unparse(os)).collect();
                gpui::SharedString::from(keys.join(" "))
            });
        let c_open = c.clone();
        extra.push(
            components::MenuExtra::new(
                t!(l, "shell-pop-out").into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    crate::popout::open_conversation(ws.clone(), c_open.clone(), cx);
                }),
            )
            .icon(components::IconName::External)
            .shortcut(pop_out_key)
            .after_notifications(),
        );
        if self.admin_menu_for(&c, cx) {
            let (root, c_leave) = (cx.entity().downgrade(), c.clone());
            extra.push(
                components::MenuExtra::new(
                    t!(l, "menu-leave-channel").into_owned(),
                    std::rc::Rc::new(move |window, cx| {
                        root.update(cx, |this, cx| {
                            this.confirm_admin(c_leave.clone(), false, window, cx)
                        })
                        .ok();
                    }),
                )
                .icon(components::IconName::Logout)
                .after_notifications()
                .danger()
                .divider_before(),
            );
        }
        self.open_menu(session, components::MenuKind::Row(c), extra, at, window, cx);
        if let Some(m) = self.menu.as_mut() {
            m.button = Some(MenuButton::Title);
            if direct {
                m.menu.update(cx, |m, cx| m.hide_levels(cx));
            }
        }
    }

    /// The menu of a conversation row of the shown workspace (right click in
    /// the sidebar): details, star, notifications and mute, mark read, pop out,
    /// copy link (when the provider links conversations), and for a channel
    /// with admin: edit, add people, leave and archive.
    fn open_conversation_menu(
        &mut self,
        c: ConversationId,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((session, ws)) = self
            .ready
            .as_ref()
            .map(|r| r.session.clone())
            .zip(self.account.clone())
        else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let root = cx.entity().downgrade();
        let os = cx.platform_info().os;
        let starred = session.read(cx).is_starred(&c);
        // A channel's entries name it ("View channel details", "Unstar channel").
        let channel = components::NotifyControls::is_channel(session.read(cx), &c);
        let (c_details, s_details) = (c.clone(), session.clone());
        let (c_star, s_star) = (c.clone(), session.clone());
        let (c_read, s_read) = (c.clone(), session.clone());
        let c_open = c.clone();
        let (c_split, split_root) = (c.clone(), root.clone());
        // Only a binding the keymap really has is shown.
        let pop_out_key = window
            .bindings_for_action(&PopOutConversation)
            .into_iter()
            .next()
            .map(|b| {
                let keys: Vec<String> = b.keystrokes().iter().map(|k| k.unparse(os)).collect();
                gpui::SharedString::from(keys.join(" "))
            });
        let extra = vec![
            components::MenuExtra::new(
                if channel {
                    t!(l, "menu-view-channel-details")
                } else {
                    t!(l, "menu-view-details")
                }
                .into_owned(),
                std::rc::Rc::new(move |window, cx| {
                    s_details.update(cx, |s, cx| s.open(c_details.clone(), cx));
                    root.update(cx, |this, cx| {
                        this.show_details(components::DetailsTab::About, window, cx)
                    })
                    .ok();
                }),
            )
            .icon(components::IconName::Info),
            components::MenuExtra::new(
                match (starred, channel) {
                    (true, true) => t!(l, "menu-unstar-channel"),
                    (true, false) => t!(l, "menu-unstar"),
                    (false, true) => t!(l, "menu-star-channel"),
                    (false, false) => t!(l, "menu-star"),
                }
                .into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    s_star.update(cx, |s, cx| s.set_starred(c_star.clone(), !starred, cx));
                }),
            )
            .icon(components::IconName::Star),
            components::MenuExtra::new(
                t!(l, "menu-mark-read").into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    s_read.update(cx, |s, cx| s.mark_conversation_read(&c_read, cx));
                }),
            )
            .icon(components::IconName::Check)
            .after_notifications(),
            components::MenuExtra::new(
                t!(l, "shell-pop-out").into_owned(),
                std::rc::Rc::new(move |_, cx| {
                    crate::popout::open_conversation(ws.clone(), c_open.clone(), cx);
                }),
            )
            .icon(components::IconName::External)
            .shortcut(pop_out_key)
            .after_notifications(),
            components::MenuExtra::new(
                t!(l, "menu-open-split").into_owned(),
                std::rc::Rc::new(move |window, cx| {
                    split_root
                        .update(cx, |this, cx| {
                            this.open_in_split(c_split.clone(), window, cx)
                        })
                        .ok();
                }),
            )
            .icon(components::IconName::PanelRight)
            .after_notifications(),
        ];
        let mut extra = extra;
        // Copy link sits with Mark as read, before Open in new window.
        if let Some(url) = session.read(cx).conversation_web_url(&c) {
            extra.insert(
                3,
                components::MenuExtra::new(
                    t!(l, "menu-copy-link").into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        components::Toasts::copy_link(url.clone(), cx);
                    }),
                )
                .icon(components::IconName::Copy)
                .after_notifications(),
            );
        }
        // "Move to <section>": the user's own sections, and back to its own
        // section while it sits in one (local; nothing goes to the provider).
        let current = session.read(cx).section_of(&c, cx);
        let mut moves: Vec<(Option<u32>, String)> = session
            .read(cx)
            .custom_sections(cx)
            .into_iter()
            .filter(|(id, _)| Some(*id) != current)
            .map(|(id, name)| (Some(id), name.to_string()))
            .collect();
        if current.is_some() {
            let direct = session
                .read(cx)
                .state()
                .conversations
                .get(&c)
                .is_some_and(|c| {
                    matches!(
                        c.kind,
                        domain::ConversationKind::Direct | domain::ConversationKind::Group
                    )
                });
            let home = if direct {
                t!(l, "menu-move-to-direct-messages")
            } else {
                t!(l, "menu-move-to-channels")
            };
            moves.push((None, home.into_owned()));
        }
        let targets: Vec<_> = moves
            .into_iter()
            .map(|(to, label)| {
                let (c_move, s_move) = (c.clone(), session.clone());
                components::MenuExtra::new(
                    label,
                    std::rc::Rc::new(move |_, cx| {
                        let op = components::SectionOp::MoveConversation {
                            conversation: c_move.0.to_string(),
                            to,
                        };
                        s_move.update(cx, |s, cx| s.section_op_now(op, cx));
                    }),
                )
            })
            .collect();
        if !targets.is_empty() {
            extra.push(
                components::MenuExtra::new(
                    t!(l, "menu-move-to").into_owned(),
                    std::rc::Rc::new(|_, _| {}),
                )
                .icon(components::IconName::Layers)
                .after_notifications()
                .divider_before()
                .with_submenu(targets),
            );
        }
        if self.admin_menu_for(&c, cx) {
            let admin = |label: String, icon, f: fn(&mut Self, ConversationId, &mut Window, &mut Context<Self>)| {
                let (root, c) = (cx.entity().downgrade(), c.clone());
                components::MenuExtra::new(
                    label,
                    std::rc::Rc::new(move |window, cx| {
                        root.update(cx, |this, cx| f(this, c.clone(), window, cx)).ok();
                    }),
                )
                .icon(icon)
                .after_notifications()
            };
            extra.extend([
                admin(
                    t!(l, "menu-edit-channel").into_owned(),
                    components::IconName::Pencil,
                    |this, c, w, cx| this.edit_channel(c, w, cx),
                ),
                admin(
                    t!(l, "menu-add-people").into_owned(),
                    components::IconName::Users,
                    |this, c, w, cx| this.invite_people(c, w, cx),
                ),
                admin(
                    t!(l, "menu-leave-channel").into_owned(),
                    components::IconName::Logout,
                    |this, c, w, cx| this.confirm_admin(c, false, w, cx),
                )
                .danger()
                .divider_before(),
                admin(
                    t!(l, "menu-archive-channel").into_owned(),
                    components::IconName::Archive,
                    |this, c, w, cx| this.confirm_admin(c, true, w, cx),
                )
                .danger(),
            ]);
        }
        // Direct and group messages: start a group with more people, or hide it.
        let (can_group, can_close) = {
            let st = session.read(cx).state();
            let kind = st.conversations.get(&c).map(|conv| {
                let own = conv.kind == domain::ConversationKind::Direct
                    && conv.peer.is_some()
                    && conv.peer == st.self_user;
                (
                    matches!(
                        conv.kind,
                        domain::ConversationKind::Direct | domain::ConversationKind::Group
                    ),
                    own,
                )
            });
            match kind {
                Some((true, own)) => (st.caps.group_direct && !own, st.caps.close_direct),
                _ => (false, false),
            }
        };
        if can_group {
            let (root, c_add) = (cx.entity().downgrade(), c.clone());
            extra.push(
                components::MenuExtra::new(
                    t!(l, "menu-add-people").into_owned(),
                    std::rc::Rc::new(move |window, cx| {
                        root.update(cx, |this, cx| {
                            this.add_to_conversation(c_add.clone(), window, cx)
                        })
                        .ok();
                    }),
                )
                .icon(components::IconName::Users)
                .after_notifications(),
            );
        }
        if can_close {
            let (s_close, c_close) = (session.clone(), c.clone());
            extra.push(
                components::MenuExtra::new(
                    t!(l, "menu-close-conversation").into_owned(),
                    std::rc::Rc::new(move |_, cx| {
                        s_close.update(cx, |s, cx| s.close_conversation_now(c_close.clone(), cx));
                    }),
                )
                .icon(components::IconName::X)
                .after_notifications(),
            );
        }
        self.open_menu(session, components::MenuKind::Row(c), extra, at, window, cx);
    }

    /// `workspace::PauseNotifications`: the pause menu of the shown workspace.
    pub fn pause_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.ready.as_ref().map(|r| r.session.clone()) else {
            return;
        };
        // Under the titlebar's bell, at the right edge.
        let at = gpui::point(
            window.viewport_size().width
                - themes::metrics::LAYOUT_POPOVER_SM
                - themes::metrics::SPACE_5,
            themes::metrics::layout_titlebar(),
        );
        let extras = self.profile_extras(&session, cx.entity().downgrade(), cx);
        self.open_menu(
            session,
            components::MenuKind::Workspace,
            extras,
            at,
            window,
            cx,
        );
    }

    /// The open notification menu, if any.
    pub fn notify_menu(&self) -> Option<&Entity<components::NotifyMenu<WorkspaceSession>>> {
        self.menu.as_ref().map(|m| &m.menu)
    }

    /// The open quick switcher, if any.
    pub fn quick_switcher(&self) -> Option<&Entity<components::QuickSwitcher>> {
        self.switcher.as_ref().map(|s| &s.picker)
    }

    /// The open keyboard shortcuts sheet, if any.
    pub fn shortcuts_sheet(&self) -> Option<&Entity<components::shortcuts_sheet::ShortcutsSheet>> {
        self.shortcuts_sheet.as_ref().map(|s| &s.sheet)
    }

    /// The open command palette, if any.
    pub fn command_palette(&self) -> Option<&Entity<CommandPalette>> {
        self.command_palette.as_ref().map(|s| &s.picker)
    }

    /// A choice in the switcher opens in the workspace it came from.
    fn pick(&mut self, item: SwitchItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.window_for(&item.workspace, cx) {
            return Self::forward(h, cx, move |root, window, cx| root.pick(item, window, cx));
        }
        match item.target {
            SwitchTarget::Conversation(c) => self.navigate(item.workspace, c, None, window, cx),
            SwitchTarget::Thread(root) => {
                self.navigate_thread(item.workspace, root, None, window, cx)
            }
            SwitchTarget::File(_) => self.reopen_file(&item, window, cx),
            SwitchTarget::Go(to) => self.go_to_destination(item.workspace, to, window, cx),
            // Only New message offers it, through `pick_scoped`.
            SwitchTarget::NewGroup => {}
            SwitchTarget::Person(u) => {
                // The DM, when there is one, else the profile.
                let Some(session) = self.workspaces.read(cx).session(&item.workspace) else {
                    return;
                };
                let dm = session
                    .read(cx)
                    .state()
                    .conversations
                    .values()
                    .find_map(|c| {
                        (c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(&u))
                            .then(|| c.id.clone())
                    });
                if let Some(dm) = dm {
                    self.navigate(item.workspace, dm, None, window, cx);
                    return;
                }
                // Start the direct message when the provider can; it opens
                // once the provider answers (`direct_opened`).
                if session.read(cx).state().caps.open_direct {
                    let name = item.label.to_string();
                    self.start_direct(item.workspace.clone(), &session, u, name, cx);
                    return;
                }
                if self.workspaces.read(cx).shown_in(self.window_id) != Some(&item.workspace) {
                    self.show_here(&item.workspace, Opening::Screen, cx);
                }
                // The window shows the new workspace once the activation has settled.
                cx.defer_in(window, move |this, window, cx| {
                    let Some(ready) = this.ready.as_ref() else {
                        return;
                    };
                    ready.session.update(cx, |s, cx| s.show_profile(u, cx));
                    this.open_profile_panel(window, cx);
                });
            }
        }
    }

    /// A switcher pick. From New message or the "+" buttons a person opens
    /// (or starts) the direct message, and the composer gets the keyboard.
    fn pick_scoped(
        &mut self,
        item: SwitchItem,
        scope: components::SwitchScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use components::SwitchScope;
        if item.target == SwitchTarget::NewGroup {
            self.message_several(window, cx);
            return;
        }
        if scope == SwitchScope::All {
            self.pick(item, window, cx);
            return;
        }
        match item.target.clone() {
            SwitchTarget::Person(u) => {
                let Some(session) = self.workspaces.read(cx).session(&item.workspace) else {
                    return;
                };
                let state = session.read(cx).state();
                let has_dm = state.conversations.values().any(|c| {
                    c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(&u)
                });
                if !has_dm {
                    // Wait for the provider: the new DM opens, then its
                    // composer gets the keyboard (`direct_opened`).
                    let name = item.label.to_string();
                    self.start_direct(item.workspace.clone(), &session, u, name, cx);
                    return;
                }
                self.pick(item, window, cx);
            }
            SwitchTarget::Conversation(_)
            | SwitchTarget::Thread(_)
            | SwitchTarget::File(_)
            | SwitchTarget::NewGroup
            | SwitchTarget::Go(_) => self.pick(item, window, cx),
        }
        // The composer of what opens gets the keyboard once it is on screen.
        cx.defer_in(window, |this, window, cx| this.focus_composer(window, cx));
    }

    /// The switcher's items for `scope`: everything, or the active workspace's
    /// channels (Channels), people and direct messages (People), or both
    /// (Compose).
    fn scoped_switch_items(&self, scope: components::SwitchScope, cx: &App) -> Vec<SwitchItem> {
        use components::SwitchScope;
        let mut items = self.switch_items(cx);
        if scope == SwitchScope::All {
            items.extend(self.recent_open_items(cx));
            items.extend(self.destination_items(cx));
            return items;
        }
        let w = self.workspaces.read(cx);
        let Some(active) = w.shown_in(self.window_id).cloned() else {
            return Vec::new();
        };
        let Some(session) = w.session(&active) else {
            return Vec::new();
        };
        let state = session.read(cx).state();
        let mut items = items
            .into_iter()
            .filter(|i| i.workspace == active)
            .filter(|i| {
                let channel = match &i.target {
                    SwitchTarget::Conversation(c) => state.conversations.get(c).is_some_and(|c| {
                        matches!(
                            c.kind,
                            domain::ConversationKind::Channel
                                | domain::ConversationKind::PrivateChannel
                        )
                    }),
                    SwitchTarget::Person(_)
                    | SwitchTarget::Thread(_)
                    | SwitchTarget::File(_)
                    | SwitchTarget::NewGroup
                    | SwitchTarget::Go(_) => false,
                };
                match scope {
                    SwitchScope::Channels => channel,
                    SwitchScope::People => !channel,
                    SwitchScope::All | SwitchScope::Compose => true,
                }
            })
            .collect::<Vec<_>>();
        // New message leads with the action to message several people.
        if scope == SwitchScope::Compose && state.caps.group_direct {
            let l = i18n::gpui::localizer(cx);
            items.insert(
                0,
                components::quick_switcher::new_group_item(
                    active,
                    t!(l, "switcher-new-group").into_owned(),
                ),
            );
        }
        items
    }

    /// What was opened lately (conversations, threads, files), newest first.
    pub fn recent_targets(&self) -> Vec<(WorkspaceKey, SwitchTarget)> {
        self.nav.recent()
    }

    /// The threads and files opened lately, as switcher rows, newest first.
    /// One whose workspace or conversation is gone is left out.
    fn recent_open_items(&self, cx: &App) -> Vec<SwitchItem> {
        let l = i18n::gpui::localizer(cx);
        let w = self.workspaces.read(cx);
        let several = w.accounts().len() > 1;
        let mut items = Vec::new();
        for (ws, opened) in self.nav.opened() {
            let Some(session) = w.session(ws) else {
                continue;
            };
            let name: gpui::SharedString = if several {
                w.accounts()
                    .iter()
                    .find(|a| &a.key == ws)
                    .map(|a| a.name.to_string().into())
                    .unwrap_or_default()
            } else {
                gpui::SharedString::default()
            };
            match opened {
                Opened::Conversation(_) | Opened::Destination(_) => {}
                Opened::Thread { root, snippet } => {
                    let state = session.read(cx).state();
                    let Some(c) = state.conversations.get(&root.conversation) else {
                        continue;
                    };
                    let place = components::media_viewer::place_label(
                        &c.kind,
                        &components::sidebar::conversation_label(
                            state,
                            &components::MemberIndex::default(),
                            c,
                            &l,
                        ),
                    );
                    let fresh = thread_snippet(&session, root, cx);
                    let snippet = fresh.as_ref().or(snippet.as_ref());
                    let mut item = components::quick_switcher::thread_item(
                        ws.clone(),
                        name,
                        root.clone(),
                        place.as_ref(),
                        snippet.map(|s| s.as_ref()),
                        &l,
                    );
                    item.keywords = snippet.map(|s| s.to_lowercase().into()).unwrap_or_default();
                    items.push(item);
                }
                Opened::File { gallery, .. } => {
                    if let Some(item) = gallery.current() {
                        items.push(components::quick_switcher::file_item(
                            ws.clone(),
                            name,
                            &item.file,
                            &l,
                        ));
                    }
                }
            }
        }
        items
    }

    /// Opens a file picked in the switcher again, in the viewer it was shown
    /// in. A file of another workspace opens once that workspace is shown (the
    /// viewers load through the active workspace).
    fn reopen_file(&mut self, item: &SwitchItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Opened::File { gallery, code }) = self.nav.find(&item.workspace, &item.target)
        else {
            return;
        };
        let (gallery, code) = (gallery.clone(), *code);
        let Some(session) = self.workspaces.read(cx).session(&item.workspace) else {
            return;
        };
        if self.workspaces.read(cx).shown_in(self.window_id) != Some(&item.workspace) {
            let ws = item.workspace.clone();
            self.show_here(&ws, Opening::Screen, cx);
            cx.defer_in(window, move |_, _, cx| {
                open_file_in_viewer(&session, gallery, code, cx)
            });
            return;
        }
        open_file_in_viewer(&session, gallery, code, cx);
    }

    /// Every conversation of every started workspace, the active one first.
    fn switch_items(&self, cx: &App) -> Vec<SwitchItem> {
        use components::SwitchKind;
        let l = i18n::gpui::localizer(cx);
        let clock = cx.global::<SettingsStore>().current().messages.clock;
        let now = components::now(cx);
        let w = self.workspaces.read(cx);
        let active = w.shown_in(self.window_id).cloned();
        let several = w.accounts().len() > 1;
        let mut accounts: Vec<_> = w.accounts().to_vec();
        accounts.sort_by_key(|a| Some(&a.key) != active.as_ref());
        let mut items = Vec::new();
        for a in accounts {
            let Some(session) = w.session(&a.key) else {
                continue;
            };
            let session = session.read(cx);
            let state = session.state();
            let index = components::MemberIndex::build(state);
            let name: gpui::SharedString = if several {
                a.name.to_string().into()
            } else {
                "".into()
            };
            // Public channels the user is not in are listed too, to open and
            // join, when the provider can join them.
            // Direct messages are the user's own even when not marked
            // joined, so a person never vanishes behind theirs.
            let admin = session.can_admin();
            let joined = |c: &domain::Conversation| {
                c.is_member
                    || matches!(
                        c.kind,
                        domain::ConversationKind::Direct | domain::ConversationKind::Group
                    )
            };
            for c in state.conversations.values().filter(|c| {
                !c.is_archived
                    && (joined(c) || (admin && c.kind == domain::ConversationKind::Channel))
            }) {
                let member = match c.kind {
                    domain::ConversationKind::Direct => {
                        c.peer.as_ref().and_then(|p| state.members.get(p))
                    }
                    _ => None,
                };
                let kind = match c.kind {
                    domain::ConversationKind::Channel => SwitchKind::Channel,
                    domain::ConversationKind::PrivateChannel => SwitchKind::PrivateChannel,
                    domain::ConversationKind::Direct => SwitchKind::Direct,
                    domain::ConversationKind::Group => SwitchKind::Group,
                };
                items.push(SwitchItem {
                    workspace: a.key.clone(),
                    target: SwitchTarget::Conversation(c.id.clone()),
                    label: components::sidebar::conversation_label(state, &index, c, &l)
                        .to_string()
                        .into(),
                    workspace_name: name.clone(),
                    unread: c.unread && !state.is_muted(c),
                    mentions: c.mentions,
                    joined: joined(c),
                    kind,
                    initials: member
                        .and_then(components::sidebar::best_name)
                        .map(|n| components::badge::initials(n.as_ref()).into())
                        .unwrap_or_default(),
                    avatar: member
                        .and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_XS.as_f32()))
                        .cloned(),
                    presence: c.peer.as_ref().and_then(|p| state.presence.get(p).copied()),
                    context: member.and_then(|m| {
                        components::quick_switcher::person_context(m, now, clock, &l)
                    }),
                    group: components::SwitchGroup::default(),
                    meta: gpui::SharedString::default(),
                    highlights: Vec::new(),
                    keywords: member
                        .map(|m| components::person_keywords(m, state, now))
                        .unwrap_or_default(),
                });
            }
            // People without a direct message: picking one starts it (or
            // opens the profile when the provider cannot).
            let with_dm: std::collections::HashSet<&domain::UserId> = state
                .conversations
                .values()
                .filter(|c| c.kind == domain::ConversationKind::Direct && !c.is_archived)
                .filter_map(|c| c.peer.as_ref())
                .collect();
            for m in state.members.values().filter(|m| {
                !m.deleted && Some(&m.id) != state.self_user.as_ref() && !with_dm.contains(&m.id)
            }) {
                items.extend(components::person_item(
                    m,
                    state,
                    name.clone(),
                    now,
                    clock,
                    &l,
                ));
            }
        }
        items
    }

    /// The open thread panel, if any.
    pub fn thread_panel<'a>(
        &self,
        cx: &'a App,
    ) -> Option<&'a Entity<ThreadPanel<WorkspaceSession>>> {
        match &self.shown(cx).right {
            Some(RightPanel::Thread(t)) => Some(&t.panel),
            _ => None,
        }
    }

    /// Shows the thread under `root` in the right panel, replacing any open one.
    pub fn open_thread_panel(
        &mut self,
        root: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session().cloned() else {
            return;
        };
        self.close_right(cx);
        self.note_panel_opened(cx);
        let session_for_draft = session.clone();
        let thread = self.new_thread_pane(session, root.clone(), window, cx);
        let focus = thread.panel.read(cx).composer().read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let right = RightPanel::Thread(thread);
        self.in_pane(cx, |p, _| {
            p.right = Some(right);
            // Alone in a split pane, the thread is what the pane holds.
            if p.chat.is_none()
                && p.collection.is_none()
                && let Some(opens) = p.content.waiting()
            {
                p.content = PaneContent::Thread {
                    opens,
                    root: root.clone(),
                };
            }
        });
        if let Some(ws) = self.workspaces.read(cx).shown_in(self.window_id).cloned() {
            let snippet = thread_snippet(&session_for_draft, &root, cx);
            self.nav.opened_thread(ws, root, snippet);
        }
        cx.notify();
    }

    /// The panel of the thread under `root` of `session`, for a pane.
    fn new_thread_pane(
        &mut self,
        session: Entity<WorkspaceSession>,
        root: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ThreadPane {
        let clock = cx.global::<SettingsStore>().current().messages.clock;
        let session_for_draft = session.clone();
        let own = session.clone();
        let panel = cx.new(|cx| ThreadPanel::new(session, root.clone(), clock, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            move |this, panel, ev: &ThreadPanelEvent, window, cx| match ev {
                ThreadPanelEvent::Close(root) => {
                    // Closed in a pane without the focus: that pane takes it.
                    if let Some(id) = this.pane_with_panel(panel, cx) {
                        this.focus_split(id, window, cx);
                    }
                    // A panel the focused pane does not show is let go here;
                    // the shown one goes with the column.
                    if this.thread_panel(cx) != Some(panel) {
                        let composer = panel.read(cx).composer().clone();
                        leave_composer(&own, &composer, thread_key(root), cx);
                        own.update(cx, |s, cx| s.close_thread(root.clone(), cx));
                    }
                    if this.thread_panel(cx).is_some() {
                        this.close_right(cx);
                    }
                    // The panel is still drawn while it slides out: it must
                    // not keep the keyboard.
                    this.focus_after_panel(window, cx);
                    cx.notify();
                }
                ThreadPanelEvent::PopOut(root) => {
                    let ws = own.read(cx).state().workspace.clone();
                    crate::popout::open_thread(ws, root.conversation.clone(), root.ts.clone(), cx);
                }
            },
        );
        let thread_composer = panel.read(cx).composer().clone();
        restore_draft_for(&session_for_draft, &thread_composer, &thread_key(&root), cx);
        ThreadPane { panel, _sub: sub }
    }

    /// The pane whose right column is `panel`.
    fn pane_with_panel(
        &self,
        panel: &Entity<ThreadPanel<WorkspaceSession>>,
        cx: &App,
    ) -> Option<PaneId> {
        self.panes.iter().find_map(|(id, pane)| {
            matches!(&pane.read(cx).right, Some(RightPanel::Thread(t)) if t.panel == *panel)
                .then_some(*id)
        })
    }

    /// A window has one plugin panel: the panes without the focus let theirs
    /// go. `moving` is the view the focused pane is about to show.
    fn close_other_plugin_panels(
        &mut self,
        moving: &client_plugin_view::ViewId,
        cx: &mut Context<Self>,
    ) {
        let focused = self.pane().entity_id();
        for pane in self.panes.values().cloned().collect::<Vec<_>>() {
            let same = match &pane.read(cx).right {
                Some(RightPanel::Plugin(p)) => p.panel.read(cx).view_id() == moving,
                _ => continue,
            };
            if pane.entity_id() == focused {
                continue;
            }
            pane.update(cx, |p, cx| {
                // The same view only moves: its plugin hears nothing.
                if same {
                    p.right = None;
                } else {
                    p.close_right(cx);
                    p.release_leaving(cx);
                }
                cx.notify();
            });
        }
    }

    /// Whether the center pane draws a composer (its toasts dock above it).
    fn composer_shown(&self, cx: &App) -> bool {
        matches!(self.phase, Phase::Ready) && self.aggregate.is_none() && self.ready.is_some() && {
            let p = self.shown(cx);
            p.collection.is_none()
                && p.chat
                    .as_ref()
                    .is_some_and(|c| c.files.is_none() && c.canvas_view.is_none())
        }
    }

    /// What the centre says while workspace `ws` has no session.
    fn start_status(
        &self,
        ws: Option<&WorkspaceKey>,
        phase: &Phase,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = *cx.theme().colors();
        let message = |text: &str| {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(colors.text_muted)
                .child(text.to_string())
                .into_any_element()
        };
        match phase {
            Phase::NoAccounts => message(&t!(cx, "shell-no-accounts")),
            Phase::Starting | Phase::Ready => message(&t!(cx, "shell-connecting")),
            Phase::Expired => div()
                .flex()
                .flex_col()
                .flex_1()
                // No session ever ran, so there is nothing cached to read.
                .child(expiry_banner(
                    cx,
                    &self.expired_workspace_name(ws, cx),
                    false,
                    {
                        let (this, ws) = (cx.entity(), ws.cloned());
                        move |window, cx| {
                            this.update(cx, |t, cx| t.sign_in_again_to(ws.clone(), window, cx))
                        }
                    },
                ))
                .into_any_element(),
            Phase::Failed(msg) => {
                // Only a failed start can be started again (not an unknown
                // provider or a failed removal).
                let retry = ws
                    .cloned()
                    .filter(|k| self.workspaces.read(cx).start_error(k).is_some())
                    .map(|key| {
                        let workspaces = self.workspaces.clone();
                        Box::new(move |_: &mut Window, cx: &mut App| {
                            workspaces.update(cx, |w, cx| w.retry(&key, cx));
                        }) as OnRetry
                    });
                let l = i18n::gpui::localizer(cx);
                let text = l.text(msg);
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .child(start_failed_strip(cx, &text, retry))
                    .child(message(&t!(cx, "shell-start-failed")))
                    .into_any_element()
            }
        }
    }

    fn center(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Each pane says what its own workspace has to say.
        if self.ready.is_none() && self.is_split() {
            return self.pane_grid(None, window, cx);
        }
        let colors = *cx.theme().colors();
        match (&self.phase, &self.ready) {
            (Phase::Ready, Some(r)) => {
                let expired = r.session.read(cx).state().session == Session::Expired;
                let mut col = div().flex().flex_col().flex_1().min_w_0().h_full();
                if let Some(e) = r.session.read(cx).bootstrap_error() {
                    let session = r.session.clone();
                    let soft = parla_tokens(cx.theme()).danger_soft;
                    col = col.child(
                        error_strip(&colors, soft, &load_failed_text(cx, e)).child(
                            components::controls::on_activate_app(
                                components::controls::compact(components::controls::button(
                                    "retry-bootstrap",
                                    t!(cx, "shell-retry").to_string(),
                                    components::controls::ButtonKind::Secondary,
                                    true,
                                    &colors,
                                ))
                                .flex_none()
                                .debug_selector(|| "retry-bootstrap".into()),
                                move |_, cx| {
                                    session.update(cx, |s, cx| s.retry_bootstrap(cx));
                                },
                            ),
                        ),
                    );
                } else if r.session.read(cx).connecting() {
                    col = col.child(
                        div()
                            .id("connecting-banner")
                            .debug_selector(|| "connecting-banner".into())
                            .px(themes::metrics::SPACE_6)
                            .py(themes::metrics::SPACE_5)
                            .bg(parla_tokens(cx.theme()).warning_soft)
                            .text_color(colors.text)
                            .text_size(themes::metrics::font_size_md())
                            .child(t!(cx, "shell-still-connecting").to_string()),
                    );
                }
                if expired {
                    let name = r.session.read(cx).state().name.to_string();
                    let name = if name.is_empty() {
                        self.expired_workspace_name(self.account.as_ref(), cx)
                    } else {
                        name
                    };
                    let cached = r
                        .session
                        .read(cx)
                        .state()
                        .windows
                        .values()
                        .any(|w| !w.is_empty());
                    col = col.child(expiry_banner(cx, &name, cached, {
                        let this = cx.entity();
                        move |window, cx| this.update(cx, |t, cx| t.sign_in_again(window, cx))
                    }));
                } else if r.session.read(cx).session_expiring_soon(cx) {
                    let name = r.session.read(cx).state().name.to_string();
                    let name = if name.is_empty() {
                        self.expired_workspace_name(self.account.as_ref(), cx)
                    } else {
                        name
                    };
                    col = col.child(expiring_banner(cx, &name, {
                        let this = cx.entity();
                        move |window, cx| this.update(cx, |t, cx| t.sign_in_again(window, cx))
                    }));
                }
                let (health, name, busy) = {
                    let sess = r.session.read(cx);
                    (
                        sess.store_health(),
                        sess.display_name().to_string(),
                        sess.store_busy(),
                    )
                };
                if health != StoreHealth::Ok {
                    let session = r.session.clone();
                    col = col.child(store_banner(cx, &name, health, busy, move |_, _, cx| {
                        session.update(cx, |s, cx| {
                            if s.store_health() == StoreHealth::Unavailable {
                                s.retry_store(cx);
                            } else {
                                s.rebuild_cache(cx);
                            }
                        });
                    }));
                }
                if crate::store_usage::StoreUsage::banner_visible(cx) {
                    col = col.child(crate::store_banner::store_full_banner(cx, |_, cx| {
                        crate::app_state::open_settings_page(
                            cx,
                            crate::settings_window::Page::Privacy,
                        )
                    }));
                }
                // Offline: a strip above the composer when one shows (the
                // MessageStates board), else at the top of the pane.
                let composer_shown = self.composer_shown(cx);
                let mut offline = None;
                if self.offline_banner_visible(cx) {
                    let session = r.session.clone();
                    let queued = {
                        let state = r.session.read(cx).state();
                        let here = self.shown(cx).chat.as_ref().map(|c| &c.conversation);
                        state
                            .outbox()
                            .iter()
                            .filter(|i| !matches!(i.state, domain::OutboxState::Failed(_)))
                            .filter(|i| here.is_none_or(|c| &i.conversation == c))
                            .count()
                    };
                    let strip = crate::offline_banner::offline_banner(cx, queued, move |_, cx| {
                        session.read(cx).retry_connection()
                    });
                    if composer_shown {
                        offline = Some(
                            div()
                                .px(themes::metrics::SPACE_7)
                                .pt(themes::metrics::SPACE_4)
                                .child(strip),
                        );
                    } else {
                        col = col.child(strip);
                    }
                }
                if self.is_split() {
                    return col
                        .child(self.pane_grid(offline, window, cx))
                        .into_any_element();
                }
                let width = self.pane_width(window, cx);
                self.pane_body(col, self.tree.focused(), width, offline, window, cx)
            }
            (phase, _) => self.start_status(self.account.as_ref(), phase, cx),
        }
    }

    /// What pane `id` shows, added to `col`; `width` is what it has.
    fn pane_body(
        &self,
        col: gpui::Div,
        id: PaneId,
        width: gpui::Pixels,
        offline: Option<gpui::Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The pane's own workspace: an unfocused pane draws and names its
        // conversation with it, not with the window's.
        let focused = id == self.tree.focused();
        let Some(session) = self.pane_session(id, cx) else {
            let ws = self.panes[&id].read(cx).waiting.clone();
            let own = ws.as_ref().filter(|_| !focused);
            let own = own.map(|ws| self.start_phase(ws, cx));
            let phase = own.as_ref().unwrap_or(&self.phase);
            return col
                .child(self.start_status(ws.as_ref(), phase, cx))
                .into_any_element();
        };
        // Sampled every frame, so the popover can fade out after it is closed.
        let pins = motion::linger(
            ("pins-motion", id.number() as usize),
            self.panes[&id]
                .read(cx)
                .pins
                .as_ref()
                .map(|p| p.popover.clone())
                .as_ref(),
            Slide::Below,
            window,
            cx,
        );
        let pane = self.panes[&id].read(cx);
        if let Some(c) = &pane.collection {
            let view = c.kind.element();
            return col
                .child(div().flex_1().min_h_0().child(view))
                .into_any_element();
        }
        match &pane.chat {
            Some(chat) => {
                // Taken out of the pane first: the toast dock below
                // needs the context for itself.
                let (timeline, composer) = (chat.timeline.clone(), chat.composer.clone());
                let live_call = chat.live_call.clone();
                let (files, canvas_view) = (chat.files.clone(), chat.canvas_view.clone());
                let pins = pins.map(|(popover, fade)| {
                    let top = session
                        .read(cx)
                        .state()
                        .conversations
                        .get(&chat.conversation)
                        .map(components::header::total_height)
                        .unwrap_or(components::header::TOTAL_HEIGHT);
                    div()
                        .absolute()
                        .top(top + themes::metrics::SPACE_2)
                        .right(themes::metrics::SPACE_5)
                        .child(fade.wrap(popover))
                });
                col.relative()
                    .children({
                        let sess = session.read(cx);
                        let state = sess.state();
                        let mut actions = header_actions_for(
                            &self.header_fns,
                            &session,
                            &chat.conversation,
                            cx.entity().downgrade(),
                            matches!(pane.right, Some(RightPanel::Details(_))),
                            focused && self.menu_opened_by(MenuButton::Title),
                            cx,
                        );
                        actions.call = focused
                            .then(|| components::header_call_pill(window, cx))
                            .flatten();
                        actions.call_two_marks = actions
                            .call
                            .as_ref()
                            .is_some_and(|p| p.read_untracked(cx).two_marks());
                        actions.width = Some(width);
                        actions.workspace = self.pane_workspace_name(id, cx);
                        actions.pane_drag = self.is_split().then(|| id.number());
                        actions.in_call = self.call_pill.is_some();
                        actions.canvas = chat.canvas.is_some();
                        actions.tab = if chat.files.is_some() {
                            components::ConversationTab::Files
                        } else if chat.canvas_view.is_some() {
                            components::ConversationTab::Canvas
                        } else {
                            components::ConversationTab::Messages
                        };
                        let tab_root = cx.entity().downgrade();
                        actions.switch_tab = Some(std::rc::Rc::new(move |tab, window, cx| {
                            tab_root
                                .update(cx, |this, cx| this.show_tab(tab, window, cx))
                                .ok();
                        }));
                        if state.caps.pins {
                            let root = cx.entity().downgrade();
                            actions.pins = Some(std::rc::Rc::new(move |id, window, cx| {
                                root.update(cx, |this, cx| {
                                    this.toggle_pins(id.clone(), window, cx)
                                })
                                .ok();
                            }));
                        }
                        // The conversation's bookmarks sit in the tab row,
                        // past a rule (the Main board), not in a bar of chips.
                        if let Some(bar) = &chat.bookmarks {
                            let bar = bar.clone();
                            let draw: std::rc::Rc<dyn Fn() -> gpui::AnyElement> =
                                std::rc::Rc::new(move || bar.clone().into_any_element());
                            actions.bookmarks = Some(draw);
                        }
                        state.conversations.get(&chat.conversation).map(|c| {
                            if focused {
                                self.header_dropped
                                    .set(components::header_dropped(state, c, &actions));
                            }
                            components::conversation_header(
                                sess,
                                state,
                                c,
                                cx.theme(),
                                &actions,
                                cx,
                            )
                        })
                    })
                    .children(live_call)
                    .map(|col| match (files, canvas_view) {
                        (Some(files), _) => col.child(div().flex_1().min_h_0().child(files)),
                        (None, Some(canvas)) => col.child(div().flex_1().min_h_0().child(canvas)),
                        (None, None) => col
                            .child(div().flex_1().min_h_0().child(
                                timeline.cached(gpui::StyleRefinement::default().size_full()),
                            ))
                            .children(focused.then(|| {
                                let toasts = components::Toasts::dock(window, cx);
                                self.over_pane_grounds(toasts, window, cx)
                            }))
                            .children(offline)
                            .child(composer),
                    })
                    .children(pins)
                    .into_any_element()
            }
            None if pane.content.waiting().is_some() => {
                col.child(self.empty_pane(id, cx)).into_any_element()
            }
            // No conversation open yet (the first run, behind the
            // tour): the board's "You're all set".
            None => {
                let (name, channels, direct) = {
                    let s = session.read(cx).state();
                    let (mut channels, mut direct) = (0, 0);
                    for c in s.conversations.values() {
                        match c.kind {
                            domain::ConversationKind::Direct | domain::ConversationKind::Group => {
                                direct += 1
                            }
                            _ if c.is_member => channels += 1,
                            _ => {}
                        }
                    }
                    (s.name.to_string(), channels, direct)
                };
                col.child(components::onboarding::welcome_pane(
                    &name, channels, direct, cx,
                ))
                .into_any_element()
            }
        }
    }
}

impl RootView {
    /// The running call's pill, while there is a call.
    pub fn call_pill(&self) -> Option<&Entity<components::CallPill>> {
        self.call_pill.as_ref().map(|h| &h.pill)
    }

    /// The centre pane shows a header row, which ends with the call's pill
    /// where the pill sits there.
    fn has_header_row(&self, cx: &App) -> bool {
        if self.aggregate.is_some() {
            return true;
        }
        let (Phase::Ready, Some(r)) = (&self.phase, &self.ready) else {
            return false;
        };
        let pane = self.shown(cx);
        pane.collection.is_some()
            || pane.chat.as_ref().is_some_and(|c| {
                r.session
                    .read(cx)
                    .state()
                    .conversations
                    .contains_key(&c.conversation)
            })
    }

    /// The call manager changed: the pill takes the new model itself (it
    /// repaints only when the model differs); only a pill that appears, goes or
    /// changes how many marks its slot holds repaints the window, once, with
    /// the cached header rows in it.
    fn call_changed(&mut self, cx: &mut Context<Self>) {
        if self.sync_call_pill(None, cx) {
            if components::CALL_PILL_PLACE == components::CallPillPlace::Header {
                cx.refresh_windows();
            }
            cx.notify();
        }
    }

    /// Creates, updates or drops the pill from the call manager's model. True
    /// when it appeared or went, or its two marks did. `row` is the width of the header row it sits
    /// in, known at render.
    fn sync_call_pill(&mut self, row: Option<gpui::Pixels>, cx: &mut Context<Self>) -> bool {
        use crate::call_manager::{CallManager, CallManagerHandle};
        let call = cx.try_global::<CallManagerHandle>().and_then(|h| {
            let m = h.0.read(cx);
            m.bar_model(cx).map(|model| (model, m.own_person(cx)))
        });
        match (call, &self.call_pill) {
            (Some((model, me)), Some(h)) => {
                let two_marks = h.pill.read(cx).two_marks();
                h.pill.update(cx, |p, cx| {
                    p.set_call(model, me, cx);
                    if let Some(row) = row {
                        p.set_row(row, cx);
                    }
                });
                return h.pill.read(cx).two_marks() != two_marks;
            }
            (None, None) => return false,
            (Some((model, me)), None) => {
                let pill = cx.new(|cx| {
                    let mut pill = components::CallPill::new(model, me, cx);
                    if let Some(row) = row {
                        pill.set_row(row, cx);
                    }
                    pill
                });
                let subs = [
                    cx.subscribe(&pill, |_, _, e: &components::CallBarEvent, cx| {
                        CallManager::bar_event(e.clone(), cx)
                    }),
                    // The open panel hides a plugin's native web view.
                    cx.subscribe(&pill, |_, _, _: &components::CallPillEvent, cx| cx.notify()),
                ];
                self.call_pill = Some(CallPillHost { pill, _subs: subs });
            }
            (None, Some(_)) => self.call_pill = None,
        }
        if components::CALL_PILL_PLACE == components::CallPillPlace::Header {
            components::set_header_call_pill(self.window_id, self.call_pill(), cx);
        }
        true
    }
}

/// Whether a history entry still points at an existing conversation.
fn nav_entry_valid<'a>(
    workspaces: &'a Entity<Workspaces>,
    cx: &'a App,
) -> impl Fn(&NavEntry) -> bool + 'a {
    move |e: &NavEntry| {
        workspaces.read(cx).session(&e.workspace).is_some_and(|s| {
            s.read(cx)
                .state()
                .conversations
                .contains_key(&e.conversation)
        })
    }
}

impl Render for RootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.lights.follow(window);
        // Counts frames drawn. A hidden window is not drawn at all (the platform
        // stops its frames), so this stays flat while hidden.
        #[cfg(feature = "fixture")]
        {
            crate::perf::note_frame();
            let at = window.mouse_position();
            crate::perf::note_frame_input(
                f32::from(at.x) as i32,
                f32::from(at.y) as i32,
                window.is_window_active(),
            );
            if crate::perf::presented::present_awaited() {
                let shown = self.perf_shown(cx);
                crate::perf::presented::note_shown(shown, cx);
            }
        }
        if crate::idle_lock::is_locked(cx) {
            let focus = self
                .lock_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            return crate::idle_lock::cover(&focus, window, cx).into_any_element();
        }
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = parla_tokens(&theme);
        // A cover that replaces the workspace (sign in, onboarding) leaves
        // no room for a native page above it.
        if self.onboarding.is_some() || self.sign_in.is_some() {
            self.sync_plugin_web(true, window, cx);
        }
        if let Some((ob, _)) = &self.onboarding {
            let error = self.error_banner(cx);
            return div()
                .debug_selector(|| "sign-in-screen".into())
                .size_full()
                .bg(colors.background)
                .text_color(colors.text)
                .font_family(components::live_settings::ui_font(cx).0)
                .text_size(components::live_settings::ui_font(cx).1)
                .children(error.map(|e| error_strip(colors, tokens.danger_soft, &e)))
                .child(titlebar::column(ob.clone()))
                .into_any_element();
        }
        if let Some((screen, _)) = &self.sign_in {
            let error = self.error_banner(cx);
            return div()
                .debug_selector(|| "sign-in-screen".into())
                .size_full()
                .bg(colors.background)
                .text_color(colors.text)
                .font_family(components::live_settings::ui_font(cx).0)
                .text_size(components::live_settings::ui_font(cx).1)
                .children(error.map(|e| error_strip(colors, tokens.danger_soft, &e)))
                .child(titlebar::column(screen.clone()))
                .into_any_element();
        }
        // The header row's width, where the pill sits in one.
        let row = (components::CALL_PILL_PLACE == components::CallPillPlace::Header)
            .then(|| self.pane_width(window, cx));
        self.sync_call_pill(row, cx);
        self.sync_covered(window, cx);

        let items = self.rail_items(cx);
        let rail_me = self.rail_self(cx);
        let me = cx.entity();
        let mut actions = self
            .rail_actions
            .get_or_insert_with(|| {
                // Built once: the callbacks hold the root weakly (no cycle), so a
                // redraw allocates none of them.
                let (w, id) = (self.workspaces.clone(), self.window_id);
                let (a, b, c) = (me.downgrade(), me.downgrade(), me.downgrade());
                RailActions {
                    scroll: Default::default(),
                    a11y: false,
                    // A workspace another window shows brings that window forward.
                    activate: std::rc::Rc::new(move |key, _, cx| {
                        w.update(cx, |w, cx| w.activate_in(Some(id), key, cx))
                    }),
                    context: std::rc::Rc::new(move |key, at, window, cx| {
                        a.update(cx, |this, cx| {
                            this.open_workspace_menu(key.clone(), at, window, cx)
                        })
                        .ok();
                    }),
                    add: std::rc::Rc::new(move |window, cx| {
                        b.update(cx, |this, cx| this.add_workspace(window, cx)).ok();
                    }),
                    aggregate: std::rc::Rc::new(move |kind, window, cx| {
                        c.update(cx, |this, cx| this.open_aggregate(kind, window, cx))
                            .ok();
                    }),
                    aggregate_open: None,
                    settings: Some(std::rc::Rc::new(|_, cx| {
                        crate::app_state::open_settings(cx)
                    })),
                    me: None,
                    live_call: None,
                }
            })
            .clone();
        actions.aggregate_open = self.aggregate_kind();
        actions.a11y = window.is_a11y_active();
        actions.me = rail_me;
        actions.live_call = cx
            .try_global::<crate::call_manager::CallManagerHandle>()
            .and_then(|h| h.0.read(cx).active(cx))
            .map(|(key, title)| {
                let root = cx.entity().downgrade();
                components::rail::RailLiveCall {
                    place: format!("#{title}").into(),
                    open: std::rc::Rc::new(move |window, cx| {
                        let (ws, c) = (key.workspace.clone(), key.conversation.clone());
                        root.update(cx, |this, cx| this.navigate(ws, c, None, window, cx))
                            .ok();
                    }),
                }
            });
        // What a sync brings is not news: the gate the sidebar uses too.
        let workspaces = self.workspaces.clone();
        let loaded = move |key: &WorkspaceKey, cx: &App| {
            workspaces
                .read(cx)
                .session(key)
                .is_some_and(|s| s.read(cx).synced())
        };
        self.rail_motion.sync(&items, &loaded, cx);
        let rail_children =
            components::rail::render_rail_moving(&items, &actions, Some(&self.rail_motion), cx);
        if actions.scroll.pending() {
            // The list is measured after its first frame; draw once more to
            // scroll the selected workspace into view.
            let me = cx.entity();
            window.on_next_frame(move |_, cx| me.update(cx, |_, cx| cx.notify()));
        }
        let sidebar_collapsed = self.committed_sidebar(cx).collapsed();
        let rail = div()
            .debug_selector(|| "workspace-rail".into())
            .key_context("Rail")
            .track_focus(&self.rail_focus)
            .flex()
            .flex_col()
            .items_center()
            .w(themes::metrics::layout_rail())
            .h_full()
            .pt(themes::metrics::SPACE_5)
            .pb(themes::metrics::SPACE_6)
            .gap(themes::metrics::SPACE_5)
            .bg(tokens.sidebar_rail)
            .border_r_1()
            .border_color(tokens.sidebar_border)
            .children(rail_children)
            .child({
                let me = cx.entity();
                components::sidebar_handle::sidebar_toggle(
                    !sidebar_collapsed,
                    &self.sidebar_labels,
                    cx,
                    move |_, cx| me.update(cx, |this, cx| this.toggle_sidebar(cx)),
                )
            });
        // Measured only while the tour shows: no extra elements otherwise.
        let tour_shown = self.tour.is_some();
        let rail = if tour_shown {
            self.tour_targets
                .track(components::tour::TourPart::Rail, rail)
        } else {
            rail
        };
        // The live width: the drag in progress counts, a closed sidebar is 0.
        let sidebar_now = self.sidebar_now(cx);
        let sidebar_w = sidebar_now.shown(window.viewport_size().width, self.sidebar_reserved(cx));
        // Closing and opening slide over `base`; a drag of the edge, a resize
        // or another width applies at once, so only how open it is moves.
        let sidebar_open = sidebar_w > themes::metrics::SPACE_0;
        let sidebar_full = if sidebar_open {
            sidebar_w
        } else {
            let mut open = sidebar_now;
            open.reopen();
            open.shown(window.viewport_size().width, self.sidebar_reserved(cx))
        };
        let sidebar_openness = components::motion::collapse_openness(
            "sidebar-openness",
            sidebar_open,
            self.sidebar_drag.is_some(),
            window,
            cx,
        );
        let sidebar_anim = sidebar_full * sidebar_openness;
        let sidebar_moving = sidebar_anim != sidebar_w;
        if let Some(a) = &self.aggregate {
            // The Later aside's room depends on the sidebar as drawn.
            a.view
                .update(cx, |v, cx| v.set_sidebar_width(sidebar_w, cx));
        }
        let sidebar = div()
            .debug_selector(|| "workspace-sidebar".into())
            .w(sidebar_anim)
            .h_full()
            .bg(tokens.sidebar_background)
            .text_color(tokens.sidebar_text)
            .border_r_1()
            .border_color(tokens.sidebar_border);
        let body = titlebar::body(
            div()
                .size_full()
                .children(self.ready.as_ref().map(|r| r.sidebar.clone())),
        );
        // Sliding, the contents keep their width (less the border) and are
        // clipped, not reflowed.
        let sidebar = if sidebar_moving {
            sidebar.flex_none().overflow_hidden().child(
                div()
                    .debug_selector(|| "sidebar-content".into())
                    .w(sidebar_full - px(1.0))
                    .h_full()
                    .child(body),
            )
        } else {
            sidebar.child(body)
        };
        let sidebar = (sidebar_anim > themes::metrics::SPACE_0).then(|| {
            if tour_shown {
                self.tour_targets
                    .track(components::tour::TourPart::Sidebar, sidebar)
            } else {
                sidebar
            }
        });
        let resize_handle = {
            let me = cx.entity();
            components::sidebar_handle::sidebar_handle(
                &SidebarHandle {
                    width: sidebar_w,
                    collapsed: sidebar_now.collapsed(),
                    dragging: self.sidebar_drag.is_some(),
                },
                &self.sidebar_labels,
                components::sidebar_handle::handle_left(
                    themes::metrics::layout_rail() + sidebar_anim,
                ),
                cx,
                move |action, window, cx| {
                    let width = window.viewport_size().width;
                    me.update(cx, |this, cx| this.sidebar_handle_action(action, width, cx))
                },
            )
        };
        if let Some(panel) = self.search_panel(cx).cloned() {
            // The context pane takes only what the hits can spare.
            let width = components::search_context_width(self.pane_width(window, cx));
            panel.update(cx, |p, _| p.set_context_width(width));
        }
        let side: Option<(gpui::AnyView, gpui::FocusHandle)> =
            if self.aggregate.is_some() || self.is_split() {
                None
            } else {
                self.shown(cx).right.as_ref().map(|p| {
                    let view = match p {
                        RightPanel::Profile(p) => p.panel.clone().into(),
                        RightPanel::Group(p) => p.panel.clone().into(),
                        RightPanel::Details(p) => p.panel.clone().into(),
                        RightPanel::Thread(p) => p.panel.clone().into(),
                        RightPanel::Plugin(p) => p.panel.clone().into(),
                    };
                    (view, p.focus_handle(cx))
                })
            };
        let panel_w = self.panel_shown(window.viewport_size().width, sidebar_w, cx);
        // The panel slides in from the right by its width and out again. Keyed
        // by the session, so another workspace's panel does not slide.
        let session = self.ready.as_ref().map(|r| r.session.entity_id());
        let panel_open = side.is_some();
        // A plugin's panel does not slide: its view can move to a window of
        // its own, so it must not stay drawn here once it has left. A split
        // window's panels are drawn in their panes, which do not slide them.
        let plugin = self.is_split() || matches!(self.shown(cx).right, Some(RightPanel::Plugin(_)));
        if plugin {
            self.panel_exit = None;
        }
        let nothing_to_slide = !panel_open && self.panel_exit.is_none();
        let covered = self.aggregate.is_some() || self.is_split();
        let uncovered = std::mem::replace(&mut self.panel_covered, covered) && !covered;
        let openness = components::motion::openness(
            gpui::ElementId::NamedInteger("side-panel".into(), session.map_or(0, |id| id.as_u64())),
            panel_open,
            plugin || nothing_to_slide || covered || uncovered || self.panel_drag.is_some(),
            window,
            cx,
        );
        let shown_panel = match (side, session) {
            (Some((view, focus)), Some(session)) => {
                if !plugin {
                    self.panel_exit = Some(PanelExit {
                        session,
                        view: view.clone(),
                        focus,
                        width: panel_w,
                    });
                }
                Some((view, panel_w))
            }
            _ => {
                let leaving = self
                    .panel_exit
                    .as_ref()
                    .filter(|e| openness > 0.0 && Some(e.session) == session)
                    .map(|e| (e.view.clone(), e.width));
                if leaving.is_none() {
                    self.panel_exit = None;
                }
                leaving
            }
        };
        // The slide is over, or another panel took its place.
        let replaced = panel_open || shown_panel.is_none();
        if replaced && !self.shown(cx).leaving.is_empty() {
            cx.defer_in(window, |this, _, cx| this.release_leaving(cx));
        }
        // A panel closed some other way may still hold the keyboard.
        if !panel_open
            && self
                .panel_exit
                .as_ref()
                .is_some_and(|e| e.focus.contains_focused(window, cx))
        {
            self.focus_after_panel(window, cx);
        }
        let panel_target = if panel_open { panel_w } else { px(0.0) };
        let panel_anim = shown_panel
            .as_ref()
            .map_or(px(0.0), |(_, width)| *width * openness);
        let panel_moving = panel_anim != panel_target;
        let panel_handle = (self.has_sized_panel(cx) && !panel_moving).then(|| {
            let me = cx.entity();
            components::sidebar_handle::panel_handle(
                panel_w,
                self.panel_drag.is_some(),
                &self.sidebar_labels,
                components::sidebar_handle::handle_left(window.viewport_size().width - panel_w),
                cx,
                move |action, window, cx| {
                    let width = window.viewport_size().width;
                    me.update(cx, |this, cx| this.panel_handle_action(action, width, cx))
                },
            )
        });
        // Empty until a thread, search or profile opens: the timeline takes the width.
        let panel = shown_panel.map(|(view, width)| {
            let panel = div()
                .debug_selector(|| "side-panel".into())
                .flex_none()
                .w(panel_anim)
                .h_full()
                .bg(colors.panel_background)
                .border_l_1()
                .border_color(colors.border);
            let body = titlebar::body(div().size_full().child(view));
            if !panel_open {
                // What it showed is already closed: it takes no more clicks.
                panel
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .w(width - px(1.0))
                            .h_full()
                            .opacity(openness)
                            .child(body),
                    )
                    .child(div().absolute().top_0().left_0().size_full().occlude())
            } else if openness < 1.0 {
                // Laid out at its final width and clipped, fading in.
                panel.overflow_hidden().child(
                    div()
                        .flex_none()
                        .w(width - px(1.0))
                        .h_full()
                        .opacity(openness)
                        .child(body),
                )
            } else {
                panel.child(body)
            }
        });
        // While either side slides, the centre has the width it ends with and is
        // clipped, so the timeline is laid out again but its text does not rewrap.
        let moving_to = (sidebar_moving || panel_moving).then(|| {
            window.viewport_size().width - themes::metrics::layout_rail() - sidebar_w - panel_target
        });
        let center = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(colors.editor_background)
            .relative()
            .debug_selector(|| "center-pane".into())
            .map(|d| {
                let body = titlebar::body(match &self.aggregate {
                    Some(a) => a
                        .view
                        .clone()
                        .cached(gpui::StyleRefinement::default().size_full())
                        .into_any_element(),
                    None => self.center(window, cx),
                });
                match moving_to {
                    Some(width) => d.overflow_hidden().child(
                        div()
                            .debug_selector(|| "center-content".into())
                            .flex_none()
                            .w(width)
                            .h_full()
                            .child(body),
                    ),
                    None => d.child(body),
                }
            })
            // A pane without a header row still shows the pill, so Leave is
            // always at hand.
            .children(
                (!self.has_header_row(cx))
                    .then(|| components::header_call_pill(window, cx))
                    .flatten()
                    .map(|pill| {
                        div()
                            .absolute()
                            .top(themes::metrics::SPACE_5)
                            .right(themes::metrics::SPACE_6)
                            .child(pill)
                    }),
            )
            // Toasts: bottom right of the pane; above a composer they dock in
            // its column instead (`center`).
            .when(!self.composer_shown(cx), |d| {
                let toasts = components::Toasts::overlay(window, cx);
                d.child(self.over_pane_grounds(toasts, window, cx))
            })
            // The incoming ring floats over the top of the main pane.
            .children(
                cx.try_global::<crate::ringer::Ringer>()
                    .and_then(|r| r.banner(cx))
                    .map(|d| {
                        components::ring_banner(
                            &d,
                            |_, _, cx| crate::ringer::Ringer::join(cx),
                            |_, _, cx| crate::ringer::Ringer::decline(cx),
                            cx,
                        )
                    }),
            );
        let call_panel = self
            .call_pill()
            .is_some_and(|p| p.read_untracked(cx).is_open());
        components::Toasts::set_call_panel(window, call_panel, cx);

        // One pane is drawn as before the split: the tree's only leaf. A split
        // window draws its panes, each with its own focus, inside the centre.
        let pane = div()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!self.is_split(), |d| d.track_focus(&self.shown(cx).focus))
            .children(self.pane_announcement(cx))
            .child(center)
            .children(panel)
            .children(self.last_pane_grounds(window, cx));

        let bar_actions = cfg!(target_os = "macos").then(|| self.titlebar_actions(cx));
        // The menu bar (macOS only) disables an item no view in the focus
        // path handles; elsewhere both are always handled.
        let (can_back, can_forward) = bar_actions
            .as_ref()
            .map_or((true, true), |a| (a.can_back, a.can_forward));
        let titlebar_bar = bar_actions.map(|actions| {
            let call = (components::CALL_PILL_PLACE == components::CallPillPlace::Titlebar)
                .then(|| self.call_pill().cloned())
                .flatten();
            titlebar::bar(
                actions,
                call,
                titlebar::WindowControls::MAC,
                window.viewport_size().width,
                cx,
            )
        });
        let (ui_font, ui_size) = components::live_settings::ui_font(cx);
        let menu = motion::linger(
            "notify-menu-motion",
            self.menu.as_ref().map(|m| (m.menu.clone(), m.at)).as_ref(),
            Slide::Below,
            window,
            cx,
        );
        if let Some(((menu, _), fade)) = &menu {
            menu.update(cx, |menu, cx| menu.set_fade(*fade, cx));
        }
        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(ui_font)
            .text_size(ui_size);
        let (crash_notice, update_notice, message_line) = {
            let b = cx.global::<ConfigBanner>();
            // The crash dialog is not a banner: dismissing banners keeps it.
            let crash = b.crash.clone();
            if b.dismissed {
                (crash, None, None)
            } else {
                (crash, b.update.clone(), b.message_line())
            }
        };
        // One launch notice at a time: the crash dialog, then a plugin turned
        // off because the previous run closed while loading it.
        let plugin_off = crash_notice
            .is_none()
            .then(|| cx.global::<ConfigBanner>().plugins_off.first().cloned())
            .flatten()
            .map(|p| plugin_off_dialog(p, window, cx));
        let crash_dialog = crash_notice.map(|crash| {
            let (open_dir, delete_dir) = (crash.dir.clone(), crash.dir.clone());
            crate::crash_dialog::render(
                crash.preview.map(Into::into),
                crate::crash_dialog::CrashActions {
                    open_folder: Box::new(move |window, cx| {
                        crate::crash::open_dir(&open_dir);
                        cx.global_mut::<ConfigBanner>().crash = None;
                        window.refresh();
                    }),
                    delete: Box::new(move |window, cx| {
                        crate::crash::delete_reports(&delete_dir);
                        cx.global_mut::<ConfigBanner>().crash = None;
                        window.refresh();
                    }),
                    keep: Box::new(|window, cx| {
                        cx.global_mut::<ConfigBanner>().crash = None;
                        window.refresh();
                    }),
                },
                window,
                cx,
            )
        });
        // A native web view floats above everything GPUI draws, so it is
        // hidden while the panel is not the one shown or any overlay is up.
        let call_panel = self.call_pill().is_some_and(|p| p.read(cx).is_open());
        self.sync_plugin_web(
            crash_dialog.is_some() || plugin_off.is_some() || call_panel,
            window,
            cx,
        );
        let mut banner_el = None;
        let bar = || {
            div()
                .id("config-banner")
                .debug_selector(|| "config-banner".into())
                .flex()
                .items_center()
                .gap(themes::metrics::SPACE_5)
                .px(themes::metrics::SPACE_5)
                .py(themes::metrics::SPACE_2)
                .bg(colors.element_background)
                .text_color(colors.text_on_accent)
                .border_t_1()
                .border_color(colors.border)
        };
        let dismissable = |line: gpui::SharedString| {
            bar()
                .cursor_pointer()
                .on_click(|_, window, cx| {
                    cx.global_mut::<ConfigBanner>().dismissed = true;
                    window.refresh();
                })
                .child(line)
                .into_any_element()
        };
        // An installed update floats as the board's card, bottom right; the
        // other phases keep the strip.
        let mut update_card = None;
        if let Some(update) = update_notice
            .as_ref()
            .filter(|u| u.phase == crate::updates::UpdatePhase::Ready)
        {
            let size = window.viewport_size();
            update_card = Some(
                gpui::deferred(
                    gpui::anchored()
                        .anchor(gpui::Anchor::BottomRight)
                        .position(gpui::point(
                            size.width - themes::metrics::SPACE_6,
                            size.height - themes::metrics::SPACE_6,
                        ))
                        // Toasts stack above the card: tell them where it is.
                        .child(
                            div()
                                .on_children_prepainted(|bounds, window, cx| {
                                    components::Toasts::set_floating_card(
                                        window,
                                        bounds.first().copied(),
                                        cx,
                                    )
                                })
                                .child(crate::update_banner::update_ready_card(cx, update)),
                        ),
                )
                .priority(1),
            );
        } else if let Some(line) = message_line {
            banner_el = Some(dismissable(line));
        }
        if update_card.is_none() {
            components::Toasts::set_floating_card(window, None, cx);
        }
        root.track_focus(&self.focus)
            // Painted before the menu, so this runs before its press-outside:
            // a stale "just closed" never stops a later press on the title.
            .capture_any_mouse_down(cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                this.menu_just_closed.clear();
                // The mouse's back and forward side buttons walk the history
                // from anywhere in the window, before any view below sees the
                // press (macOS sends some mice's side buttons as swipes; GPUI
                // turns both into this button). They dispatch the keymap's
                // actions, so they run the same commands as the keys and menu.
                if let gpui::MouseButton::Navigate(direction) = ev.button {
                    cx.stop_propagation();
                    match direction {
                        gpui::NavigationDirection::Back => {
                            window.dispatch_action(Box::new(GoBack), cx)
                        }
                        gpui::NavigationDirection::Forward => {
                            window.dispatch_action(Box::new(GoForward), cx)
                        }
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &RebuildCache, _, cx| this.rebuild_cache(cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_drag_move(cx.listener(
                |this, ev: &gpui::DragMoveEvent<SidebarEdgeDrag>, window, cx| {
                    if ev.event.pressed_button == Some(gpui::MouseButton::Left) {
                        this.drag_sidebar_to(ev.event.position.x, cx);
                    } else {
                        // Released outside the window: no drop reaches us, and
                        // GPUI keeps its drag until told to stop.
                        this.finish_sidebar_drag(window, cx);
                    }
                },
            ))
            // A release over an overlay or outside the window never reaches
            // the drop: the root hears every left release, hovered or not.
            .capture_any_mouse_up(cx.listener(|this, ev: &gpui::MouseUpEvent, window, cx| {
                if ev.button == gpui::MouseButton::Left {
                    this.finish_sidebar_drag(window, cx);
                }
            }))
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _: &gpui::MouseUpEvent, window, cx| {
                    this.finish_sidebar_drag(window, cx)
                }),
            )
            .on_drop(cx.listener(|this, _: &SidebarEdgeDrag, _, cx| this.end_sidebar_drag(cx)))
            // Only with a resizable panel: two listeners a frame the sidebar's
            // redraw budget does not pay for.
            .when(
                self.has_sized_panel(cx) || self.panel_drag.is_some(),
                |root| {
                    root.on_drag_move(cx.listener(
                        |this, ev: &gpui::DragMoveEvent<PanelEdgeDrag>, window, cx| {
                            if ev.event.pressed_button == Some(gpui::MouseButton::Left) {
                                let viewport = window.viewport_size().width;
                                this.drag_panel_to(ev.event.position.x, viewport, cx);
                            } else {
                                this.finish_sidebar_drag(window, cx);
                            }
                        },
                    ))
                    .on_drop(cx.listener(|this, _: &PanelEdgeDrag, _, cx| this.end_panel_drag(cx)))
                },
            )
            .when(
                self.sidebar_drag.is_some() || self.panel_drag.is_some(),
                |d| d.cursor_col_resize(),
            )
            .when_some(
                self.divider_press.as_ref().map(|p| p.axis),
                |d, axis| match axis {
                    crate::split::Axis::Row => d.cursor_col_resize(),
                    crate::split::Axis::Column => d.cursor_row_resize(),
                },
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::FocusNextPane, window, cx| {
                    this.cycle_focus(true, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::FocusPreviousPane, window, cx| {
                    this.cycle_focus(false, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ActivateWorkspace1, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 0);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace2, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 1);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace3, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 2);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace4, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 3);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace5, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 4);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace6, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 5);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace7, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 6);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace8, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 7);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &ActivateWorkspace9, _, cx| {
                let k = components::rail::key_at(&this.rail_items(cx), 8);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &NextWorkspace, _, cx| {
                let k = components::rail::key_step(&this.rail_items(cx), 1);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousWorkspace, _, cx| {
                let k = components::rail::key_step(&this.rail_items(cx), -1);
                this.switch_workspace(k, cx)
            }))
            .on_action(cx.listener(|this, _: &NextUnread, _, cx| this.next_unread(cx)))
            .on_action(cx.listener(|this, _: &MarkConversationRead, window, cx| {
                if !this.mark_shown_read(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(
                cx.listener(|this, _: &MarkAllRead, window, cx| this.ask_mark_all_read(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_search(window, cx)))
            .on_action(
                cx.listener(|this, _: &QuickSwitch, window, cx| {
                    this.open_quick_switcher(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::CommandPalette, window, cx| {
                    this.open_command_palette(window, cx)
                }),
            )
            .on_action(cx.listener(
                |this, _: &crate::actions::OpenKeyboardShortcuts, window, cx| {
                    this.open_shortcuts_sheet(window, cx)
                },
            ))
            .on_action(
                cx.listener(|this, _: &components::catch_up::CatchUp, window, cx| {
                    this.open_catch_up(window, cx)
                }),
            )
            .on_action(cx.listener(
                |this, _: &components::catch_up_all::CatchUpAll, window, cx| {
                    this.open_catch_up_all(window, cx)
                },
            ))
            .on_action(cx.listener(|this, _: &AllUnreads, window, cx| {
                this.open_aggregate(AggregateKind::Unreads, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AllMentions, window, cx| {
                this.open_aggregate(AggregateKind::Mentions, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AllScheduled, window, cx| {
                this.open_aggregate(AggregateKind::Scheduled, window, cx)
            }))
            // With one pane, or under a view over all workspaces, there is nothing
            // to zoom: the menu item is off.
            .when(self.is_split() && self.aggregate.is_none(), |d| {
                d.on_action(cx.listener(Self::toggle_zoom))
            })
            .when(can_back, |d| {
                d.on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            })
            .when(can_forward, |d| {
                d.on_action(
                    cx.listener(|this, _: &GoForward, window, cx| this.go_forward(window, cx)),
                )
            })
            .on_action(
                cx.listener(|this, _: &SignInAgain, window, cx| this.sign_in_again(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SignOut, window, cx| this.sign_out(window, cx)))
            .on_action(
                cx.listener(|this, _: &SetStatus, window, cx| this.set_status_action(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PauseNotifications, window, cx| {
                this.pause_notifications(window, cx)
            }))
            .on_action(cx.listener(|this, _: &RemoveWorkspace, window, cx| {
                this.remove_workspace(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DeleteAllData, window, cx| this.delete_all_data(window, cx)),
            )
            .on_action(cx.listener(|this, _: &PopOutConversation, window, cx| {
                if this.is_split() {
                    this.pop_out_pane(window, cx)
                } else {
                    this.pop_out_conversation(window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &PopOutThread, window, cx| {
                // A thread beside a conversation pops out alone; a thread pane
                // moves with its pane.
                if this.is_split() && this.shown(cx).chat.is_none() {
                    this.pop_out_pane(window, cx)
                } else {
                    this.pop_out_thread(window, cx)
                }
            }))
            // The shortcut, also from the composer; one pane keeps its own.
            .when(self.is_split(), |d| d.key_context("Split"))
            .when(self.can_pop_out(cx), |d| {
                d.on_action(
                    cx.listener(|this, _: &pane::PopOut, window, cx| this.pop_out_pane(window, cx)),
                )
            })
            .children(titlebar_bar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    // Without it the row grows to its tallest column and pushes
                    // the composer and the bottom bars out of the window.
                    .min_h_0()
                    // The resize handle and the live region are placed over it.
                    .relative()
                    .child(rail)
                    .children(sidebar)
                    .child(pane)
                    .child(resize_handle)
                    .children(panel_handle)
                    .child(components::sidebar_handle::sidebar_announcement(
                        self.sidebar_announce,
                        &self.sidebar_labels,
                    )),
            )
            // Below the columns so it never sits under the traffic lights.
            .children(banner_el)
            .children(menu.map(|((menu, at), fade)| {
                let host = div().debug_selector(|| "notify-menu-host".into());
                // A menu fading out no longer closes anything.
                let host = if fade.leaving {
                    host
                } else {
                    host.on_mouse_down_out(cx.listener(
                        |this, e: &gpui::MouseDownEvent, window, cx| {
                            // Its submenus hang outside these bounds.
                            if this
                                .notify_menu()
                                .is_some_and(|m| m.read(cx).in_submenu(&e.position))
                            {
                                return;
                            }
                            if let Some(b) = this.menu.as_ref().and_then(|m| m.button) {
                                this.menu_just_closed.closed(b);
                            }
                            this.close_menu(window, cx)
                        },
                    ))
                };
                gpui::deferred(
                    gpui::anchored()
                        .position(at)
                        .snap_to_window_with_margin(themes::metrics::SPACE_4)
                        .child(host.child(fade.wrap(menu))),
                )
                .beyond_window()
                .priority(1)
            }))
            .children(self.status.as_ref().map(|s| {
                scrim("status-scrim")
                    .debug_selector(|| "status-dialog".into())
                    .bg(tokens.bg_overlay)
                    .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                    .child(
                        div()
                            .w(themes::metrics::LAYOUT_DIALOG_STATUS)
                            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                // The "Clear after" list hangs outside this box
                                // and takes the press itself.
                                if this
                                    .status_dialog()
                                    .is_some_and(|d| d.read(cx).expiry_menu_open())
                                {
                                    return;
                                }
                                this.close_status_dialog(window, cx)
                            }))
                            .child(s.dialog.clone()),
                    )
            }))
            .children(self.app_form.as_ref().map(|f| {
                scrim("app-form-scrim")
                    .bg(tokens.bg_overlay)
                    .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                    .child(
                        div()
                            .w(themes::metrics::LAYOUT_DIALOG_STATUS)
                            .child(f.dialog.clone()),
                    )
            }))
            .children(self.profile_editor.as_ref().map(|e| {
                scrim("profile-editor-scrim")
                    .debug_selector(|| "profile-editor-dialog".into())
                    .bg(tokens.bg_overlay)
                    .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                    .child(
                        div()
                            .w(themes::metrics::LAYOUT_DIALOG_STATUS)
                            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                this.close_profile_editor(window, cx)
                            }))
                            .child(e.dialog.clone()),
                    )
            }))
            .children(self.render_admin(cx))
            .children(
                self.delete_confirm
                    .as_ref()
                    .map(|p| crate::delete_confirm::render_scrim(p, cx)),
            )
            .children(
                self.forward
                    .as_ref()
                    .map(|p| crate::forward::render_scrim(p, cx)),
            )
            .children(
                self.app_confirm
                    .as_ref()
                    .map(|pane| app_confirm::render(pane, cx)),
            )
            .children(crash_dialog)
            .children(plugin_off)
            .children(update_card)
            .children(self.switcher.as_ref().map(|s| {
                scrim("switcher-scrim")
                    .debug_selector(|| "quick-switcher".into())
                    .bg(tokens.bg_overlay)
                    .px(themes::metrics::SPACE_6)
                    .pt(themes::metrics::LAYOUT_SWITCHER_TOP)
                    .child(
                        div()
                            .w_full()
                            .max_w(themes::metrics::LAYOUT_SWITCHER_WIDTH)
                            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                this.close_quick_switcher(window, cx)
                            }))
                            .child(s.picker.clone()),
                    )
            }))
            .children(self.shortcuts_sheet.as_ref().map(|s| {
                scrim("shortcuts-sheet-scrim")
                    .px(themes::metrics::SPACE_6)
                    .pt(themes::metrics::LAYOUT_DIALOG_TOP)
                    .pb(themes::metrics::SPACE_9)
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .max_w(themes::metrics::LAYOUT_SHEET_WIDTH)
                            .max_h_full()
                            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                this.close_shortcuts_sheet(window, cx);
                            }))
                            .child(s.sheet.clone()),
                    )
            }))
            .children(self.command_palette.as_ref().map(|s| {
                scrim("command-palette-scrim")
                    .debug_selector(|| "command-palette".into())
                    .px(themes::metrics::SPACE_6)
                    .pt(themes::metrics::LAYOUT_SWITCHER_TOP)
                    .child(
                        div()
                            .w_full()
                            .max_w(themes::metrics::LAYOUT_SWITCHER_WIDTH)
                            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                                this.close_command_palette(window, cx);
                            }))
                            .child(s.picker.clone()),
                    )
            }))
            // The tour card steps aside while an overlay is open and comes back
            // when it closes.
            .children(
                self.tour
                    .as_ref()
                    .filter(|_| {
                        self.switcher.is_none()
                            && self.shortcuts_sheet.is_none()
                            && self.command_palette.is_none()
                    })
                    .map(|(t, _)| t.clone()),
            )
            .idle_input()
            .into_any_element()
    }
}

impl RootView {
    /// The name of the focused major pane, for tests and accessibility.
    pub fn focused_pane_name(&self, window: &Window, cx: &App) -> Option<&'static str> {
        self.focused_pane(window, cx).map(|p| match p {
            Pane::Rail => "rail",
            Pane::Sidebar => "sidebar",
            Pane::Timeline => "timeline",
            Pane::Composer => "composer",
            Pane::RightPanel => "right_panel",
        })
    }

    /// The focus handle of each split pane (`crate::split`), in reading order;
    /// for tests.
    #[doc(hidden)]
    pub fn split_focus_handles(&self, cx: &App) -> Vec<gpui::FocusHandle> {
        self.tree
            .leaves()
            .map(|id| self.panes[&id].read(cx).focus.clone())
            .collect()
    }

    /// The canvas each split pane has, in reading order; for tests.
    #[doc(hidden)]
    pub fn split_canvases(&self, cx: &App) -> Vec<Option<String>> {
        self.tree
            .leaves()
            .map(|id| {
                let chat = self.panes[&id].read(cx).chat.as_ref();
                chat.and_then(|c| c.canvas.as_ref())
                    .map(|f| f.0.to_string())
            })
            .collect()
    }

    /// What each split pane shows, in reading order; for tests. A
    /// conversation is its id, then `screen:<view>` and `thread:<id>/<ts>`
    /// for what is open with it; a pane with nothing is `empty`.
    #[doc(hidden)]
    pub fn split_contents(&self, cx: &App) -> Vec<String> {
        self.tree
            .leaves()
            .map(|id| {
                let pane = self.panes[&id].read(cx);
                let mut shown = Vec::new();
                if let Some(chat) = &pane.chat {
                    shown.push(chat.conversation.0.to_string());
                }
                if let Some(c) = &pane.collection {
                    shown.push(match c.kind.sidebar_view() {
                        Some(view) => format!("screen:{view:?}"),
                        None => "screen".to_string(),
                    });
                }
                if let Some(RightPanel::Thread(t)) = &pane.right {
                    let root = t.panel.read(cx).root();
                    shown.push(format!("thread:{}/{}", root.conversation.0, root.ts.0));
                }
                if shown.is_empty() {
                    shown.push("empty".to_string());
                }
                shown.join(" ")
            })
            .collect()
    }

    /// The timeline of each split pane, in reading order (`None` for a pane
    /// with no conversation); for tests and the `split4` perf scenario.
    #[doc(hidden)]
    pub fn split_timelines<'a>(
        &self,
        cx: &'a App,
    ) -> Vec<Option<&'a Entity<Timeline<WorkspaceSession>>>> {
        self.tree
            .leaves()
            .map(|id| self.panes[&id].read(cx).chat.as_ref().map(|c| &c.timeline))
            .collect()
    }

    /// The focused major pane.
    pub fn focused_pane(&self, window: &Window, cx: &App) -> Option<Pane> {
        for pane in [
            Pane::Rail,
            Pane::Sidebar,
            Pane::Timeline,
            Pane::Composer,
            Pane::RightPanel,
        ] {
            if let Some(h) = self.pane_focus_handle(pane, cx)
                && h.contains_focused(window, cx)
            {
                return Some(pane);
            }
        }
        None
    }

    /// Moves focus to `pane` when it is present.
    pub fn focus_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.pane_focus_handle(pane, cx) {
            window.focus(&h, cx);
        }
    }

    fn right_panel_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        if self.aggregate.is_some() {
            return None;
        }
        self.shown(cx).right.as_ref().map(|p| p.focus_handle(cx))
    }

    fn pane_focus_handle(&self, pane: Pane, cx: &App) -> Option<gpui::FocusHandle> {
        match pane {
            Pane::Rail => Some(self.rail_focus.clone()),
            Pane::Sidebar => self.ready.as_ref().map(|r| r.sidebar.focus_handle(cx)),
            Pane::Timeline => {
                if let Some(a) = &self.aggregate {
                    return Some(a.view.focus_handle(cx));
                }
                if let Some(c) = self.shown(cx).collection.as_ref() {
                    return Some(c.kind.focus_handle(cx));
                }
                let empty = self.is_split().then(|| self.shown(cx).focus.clone());
                self.timeline(cx).map(|t| t.focus_handle(cx)).or(empty)
            }
            Pane::Composer => {
                if self.aggregate.is_some() || self.shown(cx).collection.is_some() {
                    return None;
                }
                self.composer(cx).map(|c| c.focus_handle(cx))
            }
            Pane::RightPanel => self.right_panel_focus(cx),
        }
    }

    fn cycle_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cycle = self.focus_stops(window, cx);
        if cycle.is_empty() {
            return;
        }
        let focused = self.tree.focused();
        let current = self.focused_pane(window, cx).map(|p| {
            cycle
                .iter()
                .position(|(id, c)| *c == p && *id == focused)
                .unwrap_or(0)
        });
        let next = match current {
            None if forward => 0,
            None => cycle.len() - 1,
            Some(i) if forward => (i + 1) % cycle.len(),
            Some(i) => (i + cycle.len() - 1) % cycle.len(),
        };
        let (id, part) = cycle[next];
        // The rail and the sidebar are the window's: no pane changes for them.
        if !matches!(part, Pane::Rail | Pane::Sidebar) {
            self.focus_split(id, window, cx);
        }
        self.focus_pane(part, window, cx);
    }
}

/// Channel links and mentions in the header topic open like in a message.
/// [`header_actions`] for `open`: the callbacks are built once per session
/// (they take the conversation as an argument), only the flags per frame.
fn header_actions_for(
    cache: &std::cell::RefCell<Option<(gpui::EntityId, components::HeaderActions)>>,
    session: &Entity<WorkspaceSession>,
    open: &ConversationId,
    root: gpui::WeakEntity<RootView>,
    details_open: bool,
    title_menu_open: bool,
    cx: &App,
) -> components::HeaderActions {
    let id = session.entity_id();
    let mut cache = cache.borrow_mut();
    if cache.as_ref().is_none_or(|(s, _)| *s != id) {
        *cache = Some((id, header_actions(session, root)));
    }
    let mut a = cache.as_ref().map(|(_, a)| a.clone()).unwrap_or_default();
    a.starred = session.read(cx).is_starred(open);
    a.details_open = details_open;
    a.title_menu_open = title_menu_open;
    a.clock = cx
        .try_global::<SettingsStore>()
        .map(|s| s.current().messages.clock);
    if components::live_call_action(session.read(cx), open, cx).is_none() {
        a.live_call = None;
    }
    a
}

/// The "All notification settings..." entry of a conversation's notification
/// menu (the main window's and the pop-out's): it calls the open function
/// directly, since a dispatched action from a click cannot reach the window.
pub(crate) fn notify_settings_extra(cx: &App) -> Vec<components::MenuExtra> {
    let l = i18n::gpui::localizer(cx);
    vec![
        components::MenuExtra::new(
            t!(l, "shell-notify-settings").into_owned(),
            std::rc::Rc::new(|_, cx| {
                crate::app_state::open_settings_page(
                    cx,
                    crate::settings_window::Page::Notifications,
                );
            }),
        )
        .icon(components::IconName::Sliders),
    ]
}

/// The header's Live call button action: the one Start/Join path both the
/// main window's header and the pop-out's share.
pub(crate) fn header_live_call(session: &Entity<WorkspaceSession>) -> components::ToggleFn {
    let session = session.clone();
    std::rc::Rc::new(move |id: &ConversationId, _: &mut Window, cx: &mut App| {
        let id = id.clone();
        session.update(cx, |s, cx| {
            components::LiveCallSource::start_live_call(s, id, cx)
        });
    })
}

fn header_actions(
    session: &Entity<WorkspaceSession>,
    root: gpui::WeakEntity<RootView>,
) -> components::HeaderActions {
    let for_user = session.clone();
    let for_group = session.clone();
    let menu_root = root.clone();
    let details_root = root.clone();
    let members_root = root.clone();
    let more_root = root.clone();
    let title_root = root.clone();
    let title: components::NotifyMenuFn = std::rc::Rc::new(move |id, at, window, cx| {
        title_root
            .update(cx, |this, cx| {
                this.toggle_title_menu(id.clone(), at, window, cx)
            })
            .ok();
    });
    let notify: components::NotifyMenuFn = std::rc::Rc::new(move |id, at, window, cx| {
        menu_root
            .update(cx, |this, cx| {
                this.press_menu_button(MenuButton::Notify, window, cx, |this, w, cx| {
                    this.open_notify_controls(id.clone(), at, w, cx)
                })
            })
            .ok();
    });
    let more: components::NotifyMenuFn = std::rc::Rc::new(move |id, at, window, cx| {
        more_root
            .update(cx, |this, cx| {
                this.press_menu_button(MenuButton::More, window, cx, |this, w, cx| {
                    this.open_conversation_actions(id.clone(), at, w, cx)
                })
            })
            .ok();
    });
    let session = session.clone();
    // Stars are Parla's own (local, per workspace), so every provider has them.
    let star_session = session.clone();
    let (starred, details_open) = (false, false);
    components::HeaderActions {
        clock: None,
        tab: components::ConversationTab::Messages,
        switch_tab: None,
        canvas: false,
        pins: None,
        bookmarks: None,
        notify_menu: Some(notify),
        more_menu: Some(more),
        title_menu: Some(title),
        title_menu_open: false,
        star: Some(std::rc::Rc::new(move |id, _, cx| {
            let id = id.clone();
            star_session.update(cx, |s, cx| {
                let now = !s.is_starred(&id);
                s.set_starred(id, now, cx)
            });
        })),
        starred,
        details: Some(std::rc::Rc::new(move |_, window, cx| {
            details_root
                .update(cx, |this, cx| this.toggle_details(window, cx))
                .ok();
        })),
        details_open,
        members: Some(std::rc::Rc::new(move |_, window, cx| {
            members_root
                .update(cx, |this, cx| {
                    this.show_details(components::DetailsTab::Members, window, cx)
                })
                .ok();
        })),
        live_call: Some(header_live_call(&session)),
        call: None,
        call_two_marks: false,
        width: None,
        in_call: false,
        webinar: None,
        workspace: None,
        titlebar: None,
        pane_drag: None,
        conversation: Some(std::rc::Rc::new(move |id, _, cx| {
            session.update(cx, |s, cx| {
                if s.state().conversations.contains_key(&id) {
                    s.open(id, cx);
                }
            })
        })),
        user: Some(std::rc::Rc::new(move |user, _, cx| {
            for_user.update(cx, |s, cx| {
                components::TimelineSource::open_profile(s, user, cx)
            })
        })),
        group: Some(std::rc::Rc::new(move |id, _, cx| {
            for_group.update(cx, |s, cx| {
                components::TimelineSource::open_user_group(s, id, cx)
            })
        })),
    }
}

/// The titlebar's actions as last built.
struct TitlebarCache {
    /// The localizer (a language switch installs a new one) and the workspace
    /// name the labels were made from; `None` before the first labelling.
    labelled: Option<(Arc<i18n::Localizer>, Option<Arc<str>>)>,
    /// The callbacks and labels; the flags are set per call.
    actions: titlebar::BarActions,
}

/// The rail's own avatar and what it was built from.
struct RailSelfCache {
    session: gpui::EntityId,
    name: std::sync::Arc<str>,
    active: Option<bool>,
    avatar: Option<domain::ImageRef>,
    item: components::rail::RailSelf,
}

/// The "Remove all local data?" checklist: what always goes (`workspaces`
/// signed in), then the optional settings row (unticked). Ask history lives in
/// memory only, so it has no row.
pub fn delete_all_checklist(
    l: &i18n::Localizer,
    workspaces: usize,
) -> Vec<components::ChecklistRow> {
    use components::ChecklistRow;
    vec![
        ChecklistRow::fixed(
            t!(l, "shell-delete-all-item-workspaces", count = workspaces).into_owned(),
        ),
        ChecklistRow::fixed(t!(l, "shell-delete-all-item-credentials").into_owned()),
        ChecklistRow::fixed(t!(l, "shell-delete-all-item-ai-index").into_owned()),
        ChecklistRow::fixed(t!(l, "shell-delete-all-item-plugins").into_owned()),
        ChecklistRow::optional(t!(l, "shell-delete-all-item-settings").into_owned(), false),
    ]
}

/// Index of the settings row in [`delete_all_checklist`].
const DELETE_ALL_SETTINGS_ROW: usize = 4;

/// Whether the answer ticked "Settings, keymap and your themes".
pub fn delete_all_settings(ticked: &[bool]) -> bool {
    ticked
        .get(DELETE_ALL_SETTINGS_ROW)
        .copied()
        .unwrap_or(false)
}

/// The dialog's checklist, subtitle and "Export settings first" button, for
/// the main window and the Settings window alike.
pub fn delete_all_extras(l: &i18n::Localizer, workspaces: usize) -> app_confirm::Extras {
    app_confirm::Extras {
        checklist: delete_all_checklist(l, workspaces),
        typed: None,
        subtitle: Some(t!(l, "shell-delete-all-detail").into_owned()),
        extra: Some((
            t!(l, "shell-delete-all-export").into_owned(),
            std::rc::Rc::new(export_settings_into),
        )),
    }
}

/// "Export settings first": asks for a folder, copies the settings, keymap and
/// themes into it and says where in the still open dialog.
fn export_settings_into(
    dialog: Entity<components::ConfirmDialog>,
    _window: &mut Window,
    cx: &mut App,
) {
    let Some(paths) = crate::app_state::config_paths(cx) else {
        return;
    };
    let l = i18n::gpui::localizer(cx);
    let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some(t!(l, "shell-delete-all-export-pick").into_owned().into()),
    });
    let dialog = dialog.downgrade();
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(picked))) = rx.await else {
            return;
        };
        let Some(parent) = picked.into_iter().next() else {
            return;
        };
        let result = cx
            .background_executor()
            .spawn(async move { crate::removal::export_settings(&paths, &parent) })
            .await;
        cx.update(|cx| {
            let l = i18n::gpui::localizer(cx);
            let (text, error) = match &result {
                Ok(to) => (
                    t!(
                        l,
                        "shell-delete-all-exported",
                        path = to.display().to_string()
                    ),
                    false,
                ),
                Err(e) => (
                    t!(l, "shell-delete-all-export-failed", reason = e.to_string()),
                    true,
                ),
            };
            let text = text.into_owned();
            dialog
                .update(cx, |d, cx| d.set_status(Some(text), error, cx))
                .ok();
            if let Ok(to) = &result {
                cx.reveal_path(to);
            }
        });
    })
    .detach();
}

/// The plain text of the first message of thread `root`, when the session
/// holds it (the open thread, or the conversation's loaded messages).
fn thread_snippet(
    session: &Entity<WorkspaceSession>,
    root: &MessageId,
    cx: &App,
) -> Option<Arc<str>> {
    let s = session.read(cx);
    let state = s.state();
    let m = state
        .threads
        .get(root)
        .and_then(|t| t.root.as_ref())
        .or_else(|| components::CollectionsSource::referenced(s, root))?;
    let parser = components::CollectionsSource::content(s);
    let text = components::message_row::preview_text(&*parser, m, &state.user_groups);
    (!text.is_empty()).then(|| text.into())
}

/// Opens the open profile's picture in the media viewer, as a one-picture
/// gallery under the person's name. Only a picture the workspace serves
/// (`ImageRef::Provider`) loads in the viewer; others stay in the cover.
fn open_profile_picture(
    session: &Entity<WorkspaceSession>,
    image: &domain::ImageRef,
    cx: &mut App,
) {
    use components::ProfileSource as _;
    let domain::ImageRef::Provider(url) = image else {
        return;
    };
    let name: gpui::SharedString = {
        let s = session.read(cx);
        s.shown_profile()
            .and_then(|u| s.profile(u))
            .map(|p| p.display_name.to_string())
            .unwrap_or_default()
            .into()
    };
    let file = domain::FileRef {
        id: domain::FileId(url.0.clone()),
        name: std::sync::Arc::from(&*name),
        title: None,
        mime: std::sync::Arc::from("image/png"),
        size: 0,
        kind: domain::FileKind::Image,
        thumbs: std::sync::Arc::from([]),
        animated: std::sync::Arc::from([]),
        download: Some(url.clone()),
        preview: None,
        lines: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    };
    let item = components::media_viewer::ViewerItem {
        file,
        // Belongs to no message: the viewer keeps it (nothing says it went away).
        message: domain::MessageId {
            conversation: domain::ConversationId(std::sync::Arc::from("")),
            ts: domain::MessageTs(std::sync::Arc::from("")),
        },
        sender: name,
        created: None,
    };
    open_file_in_viewer(
        session,
        components::media_viewer::Gallery::new(vec![item], 0),
        false,
        cx,
    );
}

/// Shows `gallery` in the code viewer (`code`) or the media viewer, as a click
/// in the timeline does.
fn open_file_in_viewer(
    session: &Entity<WorkspaceSession>,
    gallery: components::media_viewer::Gallery,
    code: bool,
    cx: &mut App,
) {
    session.update(cx, |s, cx| {
        if code {
            components::TimelineSource::open_code(s, gallery, cx);
        } else {
            components::TimelineSource::open_media(s, gallery, cx);
        }
    });
}
