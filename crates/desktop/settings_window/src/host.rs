//! What the Settings window takes from the app. The window shows and edits
//! settings; the app owns the workspaces, the idle lock, the update manager,
//! the semantic indexer and the other windows. The app implements
//! [`SettingsHost`] and installs it once at startup ([`install`]); the window
//! calls it through [`host`]. Without one every call is inert (no accounts, no
//! lock), so the window's own tests need none.

use std::any::Any;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use app_core::app_confirm::Extras;
use app_core::link_handler::LinkHandlerStatus;
use domain::AccountInfo;
use gpui::{App, FocusHandle, Global, SharedString, Subscription, Window};
use settings::WorkspaceKey;
use store::{AppStore, VectorStats};

/// How a workspace's session stands, for its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStatus {
    Connected,
    Expired,
    /// No session runs (it could not start, or is still starting).
    Stopped,
}

/// One signed-in workspace, as the Workspaces page lists it.
#[derive(Clone, Debug)]
pub struct AccountRow {
    pub info: AccountInfo,
    pub status: AccountStatus,
    /// The signed-in person, when the session has loaded the directory.
    pub user: Option<String>,
    /// Whether the workspace's encrypted cache is open.
    pub store: StoreStatus,
}

/// Whether a workspace's encrypted cache could be opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreStatus {
    /// Open, or no session has tried yet.
    #[default]
    Open,
    /// The open failed: the session runs from memory.
    NotOpen,
}

/// What changed in the running workspaces, for the views that show them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceSignal {
    /// A workspace was added, removed or failed to start.
    Changed,
    /// A session signed in or expired.
    Session,
    /// A session connected or lost its connection.
    Connection,
    /// A level or sound was set for a conversation.
    NotifyPrefs,
}

/// Where one workspace's index is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexState {
    /// Another workspace goes first, or the store is not open.
    Waiting,
    Indexing,
    Done,
    Paused,
    /// The embeddings server failed; tried again on the next wake.
    Failed(ai::AiError),
    /// Remove index is deleting the vectors, after any batch in flight.
    Removing,
    /// Remove index could not delete the vectors.
    RemoveFailed,
}

/// One workspace's semantic index, as the AI page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceIndex {
    pub workspace: WorkspaceKey,
    pub name: String,
    pub stats: VectorStats,
    pub state: IndexState,
}

/// The devices a call can use: input names, then output names.
pub type DeviceLister = Arc<dyn Fn() -> (Vec<String>, Vec<String>) + Send + Sync>;

/// A callback the host runs when something the window shows changed.
pub type OnSignal = Rc<dyn Fn(WorkspaceSignal, &mut App)>;

/// A callback the host runs when something a view shows changed; the view
/// updates and notifies itself inside it.
pub type OnChange = Rc<dyn Fn(&mut App)>;

/// The app side of the Settings window. Every method has an inert default.
pub trait SettingsHost: Send + Sync + 'static {
    // Idle lock.
    /// Whether the idle lock covers the windows now.
    fn idle_locked(&self, _cx: &App) -> bool {
        false
    }
    /// Runs `on` whenever the lock locks or unlocks; `None` without a lock.
    fn observe_idle_lock(&self, _cx: &mut App, _on: OnChange) -> Option<Subscription> {
        None
    }
    /// The lock screen that covers a window, with Unlock focused.
    fn idle_cover(
        &self,
        _focus: &FocusHandle,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<gpui::Div> {
        None
    }
    /// Records input in this window on platforms without an OS idle clock.
    fn note_input(&self, _cx: &mut App) {}

    // Workspaces.
    /// The signed-in workspaces, in the manager's order.
    fn accounts(&self, _cx: &App) -> Vec<AccountRow> {
        Vec::new()
    }
    /// The signed-in workspaces' info only, in the manager's order: reads no
    /// session (the MCP page lists workspaces without their status).
    fn account_infos(&self, _cx: &App) -> Vec<domain::AccountInfo> {
        Vec::new()
    }
    /// Every running workspace drops its local database and loads again.
    fn clear_cache(&self, _cx: &mut App) {}
    /// Calls `f` when the workspaces or one of their sessions change. The
    /// returned guard keeps the watch; dropping it ends it. `None` while the
    /// app has no workspaces.
    fn watch_workspaces(&self, _cx: &mut App, _f: OnSignal) -> Option<Box<dyn Any>> {
        None
    }
    /// Signs `key` in again, in the main window.
    fn sign_in_again(&self, _key: &WorkspaceKey, _cx: &mut App) {}
    /// Signs `key` out, in the main window.
    fn sign_out(&self, _key: WorkspaceKey, _cx: &mut App) {}
    /// Opens the main window's add-workspace flow.
    fn add_workspace(&self, _cx: &mut App) {}
    /// The "Delete all data" confirmation's rows and texts.
    fn delete_all_extras(&self, _l: &i18n::Localizer, _cx: &App) -> Extras {
        Extras::default()
    }
    /// Deletes all local data (and the settings when `ticked` says so).
    fn delete_all_now(&self, _ticked: &[bool], _cx: &mut App) {}
    /// The conversations with their own notification level, per workspace.
    fn overrides_source(&self) -> Rc<dyn crate::OverridesSource> {
        Rc::new(crate::NoOverrides)
    }
    /// Plays the notification sound `id` once.
    fn preview_sound(&self, _id: &str, _cx: &App) {}

    // MCP.
    /// The store the audit table reads.
    fn audit_store(&self, _cx: &App) -> Arc<dyn AppStore> {
        Arc::new(store::MemoryAppStore::default())
    }
    /// Every open workspace with its display name.
    fn workspace_names(&self, _cx: &App) -> Vec<(WorkspaceKey, SharedString)> {
        Vec::new()
    }

    // Updates.
    /// Whether a newer release is on offer.
    fn update_offered(&self, _cx: &App) -> bool {
        false
    }
    /// When the last update check ran (unix seconds), from memory.
    fn update_last_attempt(&self, _cx: &App) -> Option<i64> {
        None
    }

    // App state.
    /// Applies a settings file that was just written, now rather than on the watcher.
    fn file_changed(&self, _cx: &mut App, _file: settings::ChangedFile) {}
    /// Applies the keymap file's new text now.
    fn keymap_written(&self, _cx: &mut App, _text: String) {}

    // Semantic index.
    /// Every workspace with its index progress.
    fn semantic_rows(&self, _cx: &App) -> Vec<WorkspaceIndex> {
        Vec::new()
    }
    /// Runs `on` whenever the indexer's progress changes.
    fn observe_semantic_index(&self, _cx: &mut App, _on: OnChange) -> Option<Subscription> {
        None
    }
    /// Reads the stored sizes again.
    fn refresh_semantic_stats(&self, _cx: &mut App) {}
    /// Starts the indexer again (a key or setting changed).
    fn restart_semantic_index(&self, _cx: &mut App) {}
    fn set_semantic_paused(&self, _ws: &WorkspaceKey, _paused: bool, _cx: &mut App) {}
    fn remove_semantic_index(&self, _ws: &WorkspaceKey, _cx: &mut App) {}

    // Calls.
    /// Lists the audio devices (runs off the main thread).
    fn device_lister(&self, _cx: &App) -> DeviceLister {
        Arc::new(|| (Vec::new(), Vec::new()))
    }
    /// Plays the ringtone `id` once on the speaker called `output` (`None`:
    /// the system output), `None` where there is no player.
    fn play_ringtone(&self, _id: &str, _output: Option<&str>) -> Option<Box<dyn FnOnce()>> {
        None
    }

    // General.
    /// What the "open links in Parla" switch can do.
    fn link_handler_status(&self, _cx: &App) -> LinkHandlerStatus {
        LinkHandlerStatus::platform()
    }

    // Advanced.
    /// Writes the redacted diagnostics file; runs off the main thread.
    fn export_diagnostics(
        &self,
        _data_dir: &Path,
        _settings: &settings::Settings,
        _now_unix: i64,
    ) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The host that does nothing.
struct NoHost;

impl SettingsHost for NoHost {}

/// The installed host, a global.
#[derive(Clone)]
pub struct SettingsHostHandle(pub Arc<dyn SettingsHost>);

impl Global for SettingsHostHandle {}

/// Installs the app's host. Call once at startup.
pub fn install(cx: &mut App, host: Arc<dyn SettingsHost>) {
    cx.set_global(SettingsHostHandle(host));
}

/// The installed host, or the inert one.
pub fn host(cx: &App) -> Arc<dyn SettingsHost> {
    static NO_HOST: std::sync::OnceLock<Arc<dyn SettingsHost>> = std::sync::OnceLock::new();
    cx.try_global::<SettingsHostHandle>().map_or_else(
        || {
            NO_HOST
                .get_or_init(|| Arc::new(NoHost) as Arc<dyn SettingsHost>)
                .clone()
        },
        |h| h.0.clone(),
    )
}
