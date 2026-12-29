//! The Settings window, wired to the app. The window lives in the
//! `settings_window` crate (`crates/desktop/settings_window`); this module
//! re-exports it at the old path and implements the one thing it asks of the
//! app, [`SettingsHost`]: the workspaces, the idle lock, the update manager,
//! the semantic indexer and the main window's actions.

pub use ::settings_window::*;

use std::any::Any;
use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use app_core::app_confirm::Extras;
use components::NotifyControls as _;
use domain::{ConversationPrefs, NotifyExtras};
use gpui::{App, Context, FocusHandle, SharedString, Subscription, Window};
use settings::WorkspaceKey;
use store::AppStore;

use crate::idle_lock::IdleLockHandle;
use crate::root_view::RootView;
use crate::workspaces::{Workspaces, WorkspacesEvent, WorkspacesHandle};

/// Installs the app's side of the window. Called once from `app_state::init`.
pub fn install_host(cx: &mut App) {
    ::settings_window::install(cx, Arc::new(AppHost));
}

struct AppHost;

/// What the Workspaces page says about a session's cache.
pub fn store_status(health: crate::session::StoreHealth) -> StoreStatus {
    match health {
        crate::session::StoreHealth::Ok => StoreStatus::Open,
        crate::session::StoreHealth::Unreadable | crate::session::StoreHealth::Unavailable => {
            StoreStatus::NotOpen
        }
    }
}

/// Runs `f` on the main window's view, later in this frame; nothing when
/// there is no main window.
fn with_root(
    cx: &mut App,
    f: impl FnOnce(&mut RootView, &mut Window, &mut Context<RootView>) + 'static,
) {
    let Some(root) = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<RootView>())
    else {
        return;
    };
    cx.defer(move |cx| {
        let _ = root.update(cx, |v, window, cx| f(v, window, cx));
    });
}

/// What [`AppHost::watch_workspaces`] keeps alive: the manager's events and
/// one subscription per running session, renewed when the set changes.
struct Watch {
    _workspaces: Subscription,
    _sessions: Rc<RefCell<Vec<Subscription>>>,
}

/// Subscribes to every running session, replacing the earlier set.
fn watch_sessions(
    w: &gpui::Entity<Workspaces>,
    on: &OnSignal,
    subs: &Rc<RefCell<Vec<Subscription>>>,
    cx: &mut App,
) {
    use crate::session::SessionEvent as E;
    let sessions: Vec<_> = w.read(cx).sessions().cloned().collect();
    let new: Vec<Subscription> = sessions
        .iter()
        .map(|s| {
            let on = on.clone();
            cx.subscribe(s, move |_, ev: &E, cx| match ev {
                E::NotifyPrefs => on(WorkspaceSignal::NotifyPrefs, cx),
                E::Session => on(WorkspaceSignal::Session, cx),
                E::Connection => on(WorkspaceSignal::Connection, cx),
                // The cache opened, failed to open or was rebuilt.
                E::Store => on(WorkspaceSignal::Changed, cx),
                _ => {}
            })
        })
        .collect();
    *subs.borrow_mut() = new;
}

impl SettingsHost for AppHost {
    fn idle_locked(&self, cx: &App) -> bool {
        crate::idle_lock::is_locked(cx)
    }

    fn observe_idle_lock(&self, cx: &mut App, on: OnChange) -> Option<Subscription> {
        let h = cx.try_global::<IdleLockHandle>().map(|h| h.0.clone())?;
        Some(cx.observe(&h, move |_, cx| on(cx)))
    }

    fn idle_cover(
        &self,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui::Div> {
        Some(crate::idle_lock::cover(focus, window, cx))
    }

    fn note_input(&self, cx: &mut App) {
        crate::idle_lock::note_app_input(cx);
    }

    fn accounts(&self, cx: &App) -> Vec<AccountRow> {
        let Some(h) = cx.try_global::<WorkspacesHandle>() else {
            return Vec::new();
        };
        let w = h.0.read(cx);
        w.accounts()
            .iter()
            .map(|account| {
                let session = w.session(&account.key);
                let status = match &session {
                    Some(s) if s.read(cx).state().session == domain::Session::Expired => {
                        AccountStatus::Expired
                    }
                    Some(_) => AccountStatus::Connected,
                    None => AccountStatus::Stopped,
                };
                // The signed-in person, when the session has loaded the directory.
                let user = session.as_ref().and_then(|s| {
                    let st = s.read(cx).state();
                    st.self_user
                        .as_ref()
                        .and_then(|u| st.members.get(u))
                        .map(|m| m.display_name.to_string())
                });
                let store = session.as_ref().map_or(StoreStatus::Open, |s| {
                    store_status(s.read(cx).store_health())
                });
                AccountRow {
                    info: account.clone(),
                    status,
                    user,
                    store,
                }
            })
            .collect()
    }

    fn account_infos(&self, cx: &App) -> Vec<domain::AccountInfo> {
        cx.try_global::<WorkspacesHandle>()
            .map(|h| h.0.read(cx).accounts().to_vec())
            .unwrap_or_default()
    }

    fn clear_cache(&self, cx: &mut App) {
        let Some(w) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let sessions: Vec<_> = w.read(cx).sessions().cloned().collect();
        for s in sessions {
            s.update(cx, |s, cx| s.clear_cache(cx));
        }
    }

    fn watch_workspaces(&self, cx: &mut App, on: OnSignal) -> Option<Box<dyn Any>> {
        let w = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone())?;
        let subs = Rc::new(RefCell::new(Vec::new()));
        watch_sessions(&w, &on, &subs, cx);
        let renew = subs.clone();
        let workspaces = cx.subscribe(&w, move |w, ev: &WorkspacesEvent, cx| {
            if matches!(
                ev,
                WorkspacesEvent::Changed | WorkspacesEvent::StartFailed(..)
            ) {
                watch_sessions(&w, &on, &renew, cx);
                on(WorkspaceSignal::Changed, cx);
            }
        });
        Some(Box::new(Watch {
            _workspaces: workspaces,
            _sessions: subs,
        }))
    }

    fn sign_in_again(&self, key: &WorkspaceKey, cx: &mut App) {
        let key = key.clone();
        with_root(cx, move |root, _, cx| root.sign_in_again_for(&key, cx));
    }

    fn sign_out(&self, key: WorkspaceKey, cx: &mut App) {
        with_root(cx, move |root, window, cx| {
            root.sign_out_key(key, window, cx)
        });
    }

    fn add_workspace(&self, cx: &mut App) {
        with_root(cx, |root, window, cx| root.add_workspace(window, cx));
    }

    fn delete_all_extras(&self, l: &i18n::Localizer, cx: &App) -> Extras {
        let workspaces = cx
            .try_global::<WorkspacesHandle>()
            .map_or(0, |w| w.0.read(cx).accounts().len());
        crate::root_view::delete_all_extras(l, workspaces)
    }

    fn delete_all_now(&self, ticked: &[bool], cx: &mut App) {
        let settings = crate::root_view::delete_all_settings(ticked);
        with_root(cx, move |root, _, cx| root.delete_all_now(settings, cx));
    }

    fn overrides_source(&self) -> Rc<dyn OverridesSource> {
        Rc::new(Sessions)
    }

    fn preview_sound(&self, id: &str, cx: &App) {
        if let Some(n) = cx.try_global::<crate::notifications::Notifications>() {
            n.clone().preview_sound(id);
        }
    }

    fn audit_store(&self, cx: &App) -> Arc<dyn AppStore> {
        crate::mcp_host::McpHost::audit_store(cx)
    }

    fn workspace_names(&self, cx: &App) -> Vec<(WorkspaceKey, SharedString)> {
        crate::mcp_status::workspace_names(cx)
    }

    fn update_offered(&self, cx: &App) -> bool {
        cx.try_global::<crate::updates::UpdateManagerHandle>()
            .is_some_and(|h| h.0.read(cx).offered())
    }

    fn update_last_attempt(&self, cx: &App) -> Option<i64> {
        cx.try_global::<crate::updates::UpdateManagerHandle>()
            .and_then(|h| h.0.read(cx).checker().last_attempt())
    }

    fn link_handler_status(&self, cx: &App) -> app_core::link_handler::LinkHandlerStatus {
        crate::link_handler::LinkHandlers::status(cx)
    }

    fn file_changed(&self, cx: &mut App, file: settings::ChangedFile) {
        crate::app_state::handle_change(cx, file);
    }

    fn keymap_written(&self, cx: &mut App, text: String) {
        crate::app_state::keymap_written(cx, text);
    }

    fn semantic_rows(&self, cx: &App) -> Vec<WorkspaceIndex> {
        cx.try_global::<crate::semantic_index::SemanticIndexer>()
            .map(|g| g.table_rows())
            .unwrap_or_default()
    }

    fn observe_semantic_index(&self, cx: &mut App, on: OnChange) -> Option<Subscription> {
        Some(cx.observe_global::<crate::semantic_index::SemanticIndexer>(move |cx| on(cx)))
    }

    fn refresh_semantic_stats(&self, cx: &mut App) {
        crate::semantic_index::refresh_stats(cx);
    }

    fn restart_semantic_index(&self, cx: &mut App) {
        crate::semantic_index::restart(cx);
    }

    fn set_semantic_paused(&self, ws: &WorkspaceKey, paused: bool, cx: &mut App) {
        crate::semantic_index::set_paused(ws, paused, cx);
    }

    fn remove_semantic_index(&self, ws: &WorkspaceKey, cx: &mut App) {
        crate::semantic_index::remove_index(ws, cx);
    }

    fn device_lister(&self, cx: &App) -> DeviceLister {
        crate::call_manager::device_lister(cx)
    }

    fn play_ringtone(&self, id: &str, output: Option<&str>) -> Option<Box<dyn FnOnce()>> {
        crate::platform::play_ringtone_on(id, false, output)
    }

    fn export_diagnostics(
        &self,
        data_dir: &Path,
        settings: &settings::Settings,
        now_unix: i64,
    ) -> io::Result<PathBuf> {
        crate::diagnostics::export(
            data_dir,
            settings,
            now_unix,
            crate::providers::redaction_rules(),
        )
    }
}

/// The running sessions: the same state and calls as the bell menu.
struct Sessions;

impl OverridesSource for Sessions {
    fn rows(&self, cx: &App) -> Vec<OverrideRow> {
        let Some(h) = cx.try_global::<WorkspacesHandle>() else {
            return Vec::new();
        };
        let w = h.0.read(cx);
        let mut rows = Vec::new();
        for account in w.accounts() {
            let Some(session) = w.session(&account.key) else {
                continue;
            };
            let s = session.read(cx);
            let state = s.state();
            for o in domain::notify_overrides(state) {
                let Some(kind) = state.conversations.get(o.conversation).map(|c| c.kind) else {
                    continue;
                };
                rows.push(OverrideRow {
                    workspace: account.key.clone(),
                    workspace_name: account.name.to_string().into(),
                    conversation: o.conversation.clone(),
                    kind,
                    name: s.label_of(o.conversation, cx).into(),
                    prefs: o.prefs,
                    extras: o.extras,
                });
            }
        }
        rows
    }

    fn set(&self, row: &OverrideRow, prefs: ConversationPrefs, extras: NotifyExtras, cx: &mut App) {
        let Some(session) = cx
            .try_global::<WorkspacesHandle>()
            .and_then(|h| h.0.read(cx).session(&row.workspace))
        else {
            return;
        };
        let c = row.conversation.clone();
        session.update(cx, |s, cx| {
            if s.conversation_prefs(&c) != prefs {
                s.set_conversation_prefs(c.clone(), prefs, cx);
            }
            if s.notify_extras(&c) != extras {
                s.set_notify_extras(c, extras, cx);
            }
        });
    }
}
