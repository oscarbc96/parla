//! The multi-workspace manager: one [`WorkspaceSession`] per signed-in
//! account, all started at once; lean mode for workspaces nobody is looking at;
//! removal of one workspace and "Delete all data".

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use components::{
    ActivityRow, AggregateSource, LaterItem, MentionItem, MentionLine, PreviewCache, ScheduledItem,
    SendLaterConfig, UnreadItem, WorkspaceTag,
};
use domain::{
    AccountInfo, ChatProvider, ConversationId, Input, ProviderError, WorkspaceRef, all_mentions,
    all_scheduled, all_unreads,
};
use gpui::{
    App, AppContext as _, BorrowAppContext as _, Context, Entity, EventEmitter, SharedString, Task,
};
use settings::WorkspaceKey;
use store::Store;
use store_sqlite::SqliteStore;

use crate::providers::{ProviderRegistry, RemoveError};
use crate::removal::{AppDirs, remove_dir_all_checked, remove_workspace_media};
use crate::root_view::SqliteHandle;
use crate::session::WorkspaceSession;

/// A removed workspace added again starts off for AI, as any new one does.
fn forget_opt_in(key: &WorkspaceKey, cx: &mut App) {
    let Some(paths) = crate::app_state::config_paths(cx) else {
        return;
    };
    let Some(ai) = cx
        .try_global::<settings::SettingsStore>()
        .map(|s| &s.current().ai)
        .filter(|ai| ai.is_opted_in(key))
    else {
        return;
    };
    let name = key.to_string();
    let left: Vec<&String> = ai.opted_in.iter().filter(|w| **w != name).collect();
    let json = serde_json::to_string(&left).expect("strings");
    if settings::edit_file(&paths.settings, &["ai", "opted_in"], &json).is_err() {
        crate::log::warn("could not opt the removed workspace out of AI");
        return;
    }
    cx.update_global::<settings::SettingsStore, _>(|s, _| s.reload());
}

/// Name of the non-secret app state file in the data dir.
const STATE_FILE: &str = "state.json";

#[derive(Debug)]
pub enum WorkspacesEvent {
    /// The set of sessions, the accounts or a lean flag changed.
    Changed,
    /// The server renamed a workspace.
    Renamed,
    /// A main window now shows this workspace: the window that switched, or
    /// `None` without main windows (headless, tests).
    Activated(WorkspaceKey, Option<gpui::WindowId>),
    /// No registered provider owns this account.
    UnknownProvider(WorkspaceKey),
    /// A workspace has overdue local schedules to ask about.
    LatePrompt(WorkspaceKey),
    /// A workspace could not start (an expired session included).
    StartFailed(WorkspaceKey, ProviderError),
    /// A failed start is being tried again.
    Retrying(WorkspaceKey),
    /// No workspace was left, and one that could not be removed is back.
    Restored,
    /// A queued link is ready to open now.
    OpenLink(String),
}

struct Entry {
    key: WorkspaceKey,
    session: Entity<WorkspaceSession>,
    provider: Arc<dyn ChatProvider>,
    /// The one-shot lean timer, while the workspace is hidden.
    timer: Option<Task<()>>,
    /// Preview texts of its rows in the Later aside (bounded; per workspace,
    /// since message ids repeat across workspaces).
    later_previews: PreviewCache,
    /// The session's workspace name, as last told to the windows.
    name: Arc<str>,
}

/// Why a main window comes to show a workspace: which pane of a split window
/// it goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Opening {
    /// The workspace itself (its rail icon, its keys): a pane that shows it
    /// takes the focus.
    #[default]
    Workspace,
    /// The conversation its session opens in the same update: the pane that
    /// shows it takes the focus, else it fills the focused one.
    Conversation,
    /// A screen or a panel, opened next: it fills the focused pane.
    Screen,
}

/// A main window and the workspace it shows (one per window, switched
/// independently).
struct MainWindow {
    handle: gpui::AnyWindowHandle,
    workspace: Option<WorkspaceKey>,
    /// Presented on screen: its workspace is looked at.
    visible: bool,
    /// What the panes of a split window show ([`Workspaces::set_panes`]).
    panes: Vec<(WorkspaceKey, Option<ConversationId>)>,
    /// Why it was last told to show `workspace`, until its view follows.
    opening: Opening,
}

impl MainWindow {
    /// Whether `key` is on screen here: the focused pane's or another's. A
    /// workspace is in one main window.
    fn shows(&self, key: &WorkspaceKey) -> bool {
        self.workspace.as_ref() == Some(key) || self.panes.iter().any(|(k, _)| k == key)
    }
}

pub struct Workspaces {
    registry: ProviderRegistry,
    store: Arc<dyn Store>,
    sqlite: Option<SqliteStore>,
    dirs: Option<AppDirs>,
    accounts: Vec<AccountInfo>,
    entries: Vec<Entry>,
    /// The workspace of the main window in front (persisted); with no main
    /// window, the one shown when a window opens.
    active: Option<WorkspaceKey>,
    /// Without main windows: whether "the" window is presented.
    window_visible: bool,
    /// Open main windows, the one in front first.
    windows: Vec<MainWindow>,
    /// Orders the background `state.json` writes: newest wins, one at a time.
    active_writes: Arc<(std::sync::atomic::AtomicU64, std::sync::Mutex<()>)>,
    /// No window yet (`parla --headless`): every workspace goes lean at once.
    headless: bool,
    /// The idle lock is on: every workspace is lean until it is lifted.
    locked: bool,
    /// Workspaces that finished starting while locked: their sessions (and
    /// stores) open at unlock.
    deferred: Vec<(Arc<dyn ChatProvider>, Arc<dyn domain::ProviderFactory>)>,
    started: bool,
    /// Open pop-out windows per workspace; any keeps it out of lean mode.
    popouts: HashMap<WorkspaceKey, usize>,
    /// Inbound links waiting for the workspace sessions they need.
    pending_links: Vec<String>,
    /// Workspace starts not finished yet (success or failure).
    start_outstanding: usize,
    /// Per workspace, bumped by every start and stop: a start that finishes
    /// after a later one or after a removal is stale and dropped.
    start_gen: HashMap<WorkspaceKey, u64>,
    /// Why the last start of a workspace failed, until it starts again or is
    /// removed: a window that shows it later says so.
    start_errors: HashMap<WorkspaceKey, ProviderError>,
    /// The MCP sends of every session, so a session replaced by a re-sign-in
    /// keeps them and one idempotency key cannot post in two workspaces.
    send_ledger: crate::send_ledger::SendLedger,
}

/// The manager entity, so views and actions can reach it.
pub struct WorkspacesHandle(pub Entity<Workspaces>);

impl gpui::Global for WorkspacesHandle {}

impl EventEmitter<WorkspacesEvent> for Workspaces {}

impl Workspaces {
    /// `store` is used when the app runs without the encrypted store. The
    /// encrypted store and the data and cache dirs come from the
    /// [`SqliteHandle`] and [`AppDirs`] globals when set.
    pub fn new(registry: &ProviderRegistry, store: Arc<dyn Store>, cx: &mut Context<Self>) -> Self {
        Self {
            registry: registry.clone(),
            store,
            sqlite: cx.try_global::<SqliteHandle>().map(|h| h.0.clone()),
            dirs: cx.try_global::<AppDirs>().cloned(),
            accounts: registry.account_infos(),
            entries: Vec::new(),
            active: None,
            window_visible: true,
            windows: Vec::new(),
            active_writes: Default::default(),
            headless: false,
            locked: false,
            deferred: Vec::new(),
            started: false,
            popouts: HashMap::new(),
            pending_links: Vec::new(),
            start_outstanding: 0,
            start_gen: HashMap::new(),
            start_errors: HashMap::new(),
            send_ledger: Default::default(),
        }
    }

    /// Overrides the data and cache dirs (tests use scratch dirs).
    pub fn with_dirs(mut self, data: PathBuf, cache: PathBuf) -> Self {
        self.dirs = Some(AppDirs { data, cache });
        self
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Entity<WorkspaceSession>> {
        self.entries.iter().map(|e| &e.session)
    }

    pub fn active(&self) -> Option<&WorkspaceKey> {
        self.active.as_ref()
    }

    pub fn session(&self, key: &WorkspaceKey) -> Option<Entity<WorkspaceSession>> {
        self.entries
            .iter()
            .find(|e| &e.key == key)
            .map(|e| e.session.clone())
    }

    /// Why `key` has no session: the error its last start ended with. `None`
    /// while it runs or is still starting.
    pub fn start_error(&self, key: &WorkspaceKey) -> Option<&ProviderError> {
        self.start_errors.get(key)
    }

    /// The active workspace's session, once it has started.
    pub fn active_session(&self) -> Option<Entity<WorkspaceSession>> {
        self.active.as_ref().and_then(|k| self.session(k))
    }

    pub fn accounts(&self) -> &[AccountInfo] {
        &self.accounts
    }

    /// Open main windows.
    pub fn main_windows(&self) -> usize {
        self.windows.len()
    }

    fn window_index(&self, id: gpui::WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.handle.window_id() == id)
    }

    /// The workspace main window `id` shows; the active one for a window the
    /// manager does not know.
    pub fn shown_in(&self, id: gpui::WindowId) -> Option<&WorkspaceKey> {
        match self.window_index(id) {
            Some(i) => self.windows[i].workspace.as_ref(),
            None => self.active.as_ref(),
        }
    }

    /// The name menus and window titles give `key`: the session's, else the
    /// account's, else its id; `None` for a workspace with no account.
    pub fn display_name(&self, key: &WorkspaceKey, cx: &App) -> Option<gpui::SharedString> {
        let a = self.accounts.iter().find(|a| &a.key == key)?;
        let session = self.session(key).map(|s| s.read(cx).state().name.clone());
        let name = session
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| a.name.clone());
        Some(if name.is_empty() {
            a.key.id.0.clone().into()
        } else {
            name.to_string().into()
        })
    }

    /// Tells the windows and menus when the server renamed `key`.
    fn check_rename(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        let Some(e) = self.entries.iter_mut().find(|e| &e.key == key) else {
            return;
        };
        let name = e.session.read(cx).state().name.clone();
        if e.name != name {
            e.name = name;
            cx.emit(WorkspacesEvent::Renamed);
        }
    }

    /// Whether `id` is a main window (not Settings, a pop-out or a call window).
    pub fn is_main_window(&self, id: gpui::WindowId) -> bool {
        self.window_index(id).is_some()
    }

    /// The session main window `id` shows, once it has started.
    pub fn session_in(&self, id: gpui::WindowId) -> Option<Entity<WorkspaceSession>> {
        self.shown_in(id).and_then(|k| self.session(k))
    }

    /// The main windows, front first, with the workspace each shows.
    pub fn main_window_order(
        &self,
    ) -> impl Iterator<Item = (gpui::WindowId, Option<&WorkspaceKey>)> {
        self.windows
            .iter()
            .map(|w| (w.handle.window_id(), w.workspace.as_ref()))
    }

    /// The main window in front.
    pub fn front_window(&self) -> Option<gpui::AnyWindowHandle> {
        self.windows.first().map(|w| w.handle)
    }

    /// The main window that shows `key` (the frontmost one).
    pub fn window_showing(&self, key: &WorkspaceKey) -> Option<gpui::AnyWindowHandle> {
        self.windows.iter().find(|w| w.shows(key)).map(|w| w.handle)
    }

    /// Whether a main window other than `id` shows `key`.
    pub fn shown_elsewhere(&self, key: &WorkspaceKey, id: gpui::WindowId) -> bool {
        self.windows
            .iter()
            .any(|w| w.handle.window_id() != id && w.shows(key))
    }

    /// The first workspace (rail order) no main window shows.
    pub fn next_unshown(&self) -> Option<WorkspaceKey> {
        self.accounts
            .iter()
            .map(|a| &a.key)
            .find(|k| !self.windows.iter().any(|w| w.shows(k)))
            .cloned()
    }

    /// A main window opened on `workspace` (the active one when `None`); it
    /// is in front.
    pub fn add_window(
        &mut self,
        handle: gpui::AnyWindowHandle,
        workspace: Option<WorkspaceKey>,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let id = handle.window_id();
        self.windows.retain(|w| w.handle.window_id() != id);
        let workspace = workspace
            .filter(|k| self.accounts.iter().any(|a| &a.key == k))
            .or_else(|| self.active.clone());
        self.windows.insert(
            0,
            MainWindow {
                handle,
                workspace: workspace.clone(),
                visible,
                panes: Vec::new(),
                opening: Opening::default(),
            },
        );
        if let Some(k) = workspace {
            self.active = Some(k.clone());
            self.show_media(&k, id, cx);
        }
        self.refresh_all(cx);
        self.changed(cx);
    }

    /// Main window `id` closed: its workspace is no longer looked at there.
    pub fn remove_window(&mut self, id: gpui::WindowId, cx: &mut Context<Self>) {
        let Some(i) = self.window_index(id) else {
            return;
        };
        let gone = self.windows.remove(i);
        for (k, _) in &gone.panes {
            self.refresh_timer(k, cx);
        }
        crate::media::unbind_window(cx, id);
        if let Some(front) = self.windows.first().and_then(|w| w.workspace.clone()) {
            self.active = Some(front);
        }
        if let Some(k) = gone.workspace {
            self.refresh_timer(&k, cx);
        }
        self.changed(cx);
    }

    /// Main window `id` came to the front: its workspace is the active one
    /// (the tray's pause and the next launch follow it).
    pub fn window_focused(&mut self, id: gpui::WindowId, cx: &mut Context<Self>) {
        let Some(i) = self.window_index(id) else {
            return;
        };
        let w = self.windows.remove(i);
        let key = w.workspace.clone();
        self.windows.insert(0, w);
        if let Some(k) = key
            && self.active.as_ref() != Some(&k)
        {
            self.active = Some(k.clone());
            self.write_active(&k, cx);
            crate::tray::Tray::request(cx);
        }
    }

    /// Main window `id` was presented or hidden (covered, minimised, closed
    /// to the tray).
    pub fn set_window_visible_in(
        &mut self,
        id: gpui::WindowId,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.window_index(id) else {
            return;
        };
        if self.windows[i].visible == visible {
            return;
        }
        self.windows[i].visible = visible;
        if let Some(k) = self.windows[i].workspace.clone() {
            self.refresh_timer(&k, cx);
        }
    }

    /// Main window `id` loads images through `key`'s cache.
    fn show_media(&self, key: &WorkspaceKey, id: gpui::WindowId, cx: &mut App) {
        self.install_media(key, false, cx);
        crate::media::bind_window(cx, id, key);
        if let Some(a) = self.active.clone() {
            self.activate_media(&a, cx);
        }
    }

    /// Main windows that opened before any workspace was known show the
    /// active one.
    fn fill_unset(&mut self) {
        let Some(k) = self.active.clone() else {
            return;
        };
        for w in self.windows.iter_mut().filter(|w| w.workspace.is_none()) {
            w.workspace = Some(k.clone());
        }
    }

    fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.entries.iter().map(|e| e.key.clone()).collect();
        for k in keys {
            self.refresh_timer(&k, cx);
        }
    }

    pub fn registry(&self) -> &ProviderRegistry {
        &self.registry
    }

    /// Lean timers still pending (one per hidden, not yet lean workspace).
    pub fn lean_timers(&self) -> usize {
        self.entries.iter().filter(|e| e.timer.is_some()).count()
    }

    /// Starts every account of every provider at once. The workspace that was
    /// active last time (from `state.json`), else the first, becomes active.
    pub fn start_all(&mut self, cx: &mut Context<Self>) {
        self.started = true;
        self.accounts = self.registry.account_infos();
        let keys: Vec<WorkspaceKey> = self.accounts.iter().map(|a| a.key.clone()).collect();
        if self.active.is_none() {
            let saved = self.read_active();
            self.active = domain::launch_key(&keys, saved.as_ref());
        }
        self.fill_unset();
        if keys.is_empty() {
            // No workspaces will start: queued https permalinks can fall back now.
            self.process_pending(cx, true);
        }
        for key in keys {
            self.start(key, cx);
        }
    }

    /// Starts one account through its factory and adds (or replaces) its
    /// session. Used at startup and after a new sign-in.
    pub fn start(&mut self, key: WorkspaceKey, cx: &mut Context<Self>) {
        let Some(factory) = self.registry.factory_for(&key) else {
            cx.emit(WorkspacesEvent::UnknownProvider(key));
            self.process_pending(cx, self.start_outstanding == 0);
            return;
        };
        if !self.accounts.iter().any(|a| a.key == key) {
            self.accounts = self.registry.account_infos();
        }
        self.start_outstanding += 1;
        self.start_errors.remove(&key);
        let generation = self.bump_start_gen(&key);
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let k = key.clone();
            let f = factory.clone();
            let start = async move { f.start(&k).await };
            let result = match handle {
                Some(h) => h
                    .spawn(start)
                    .await
                    .unwrap_or_else(|e| Err(ProviderError::Other(e.to_string()))),
                None => start.await,
            };
            this.update(cx, |w, cx| match result {
                _ if w.start_gen.get(&key) != Some(&generation) => {
                    // Removed or restarted while starting: drop the late result.
                    w.start_outstanding = w.start_outstanding.saturating_sub(1);
                    let done = w.start_outstanding == 0;
                    w.process_pending(cx, done);
                }
                Ok(provider) => w.add_session(provider, factory, cx),
                Err(e) => {
                    w.start_outstanding = w.start_outstanding.saturating_sub(1);
                    let done = w.start_outstanding == 0;
                    w.start_errors.insert(key.clone(), e.clone());
                    cx.emit(WorkspacesEvent::StartFailed(key, e));
                    w.process_pending(cx, done);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Starts `key` again after a failed start. Nothing while it runs or is
    /// starting, so each click starts it once.
    pub fn retry(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        if self.start_errors.contains_key(key) {
            cx.emit(WorkspacesEvent::Retrying(key.clone()));
            self.start(key.clone(), cx);
        }
    }

    /// A new or re-signed-in account: starts it and makes it the active one.
    pub fn adopt(&mut self, key: WorkspaceKey, cx: &mut Context<Self>) {
        self.accounts = self.registry.account_infos();
        let previous = self.active.replace(key.clone());
        // The window in front shows it.
        let shown = self
            .windows
            .first_mut()
            .and_then(|w| w.workspace.replace(key.clone()));
        for prev in [previous, shown].into_iter().flatten() {
            if prev != key {
                self.refresh_timer(&prev, cx);
            }
        }
        if let Some(id) = self.front_window().map(|h| h.window_id()) {
            crate::media::bind_window(cx, id, &key);
        }
        self.write_active(&key, cx);
        self.start(key, cx);
    }

    /// The account was signed out elsewhere: drops its session and shows the
    /// next workspace, if any.
    pub fn forget(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        self.stop(key, cx);
        self.clear_popout_count(key);
        Self::close_popouts_later(key, cx);
        self.accounts = self.registry.account_infos();
        self.next_active(key, cx);
        self.changed(cx);
    }

    fn add_session(
        &mut self,
        provider: Arc<dyn ChatProvider>,
        factory: Arc<dyn domain::ProviderFactory>,
        cx: &mut Context<Self>,
    ) {
        self.start_outstanding = self.start_outstanding.saturating_sub(1);
        if self.locked {
            // No store opens and no key is read while locked.
            let key = provider.workspace().clone();
            self.deferred.retain(|(p, _)| p.workspace() != &key);
            self.deferred.push((provider, factory));
            return;
        }
        self.open_session(provider, factory, cx);
    }

    fn open_session(
        &mut self,
        provider: Arc<dyn ChatProvider>,
        factory: Arc<dyn domain::ProviderFactory>,
        cx: &mut Context<Self>,
    ) {
        let key = provider.workspace().clone();
        // A restart after re-sign-in keeps the open conversation.
        let reopen = self
            .session(&key)
            .and_then(|s| s.read(cx).selected().cloned());
        let replacing = self.session(&key).is_some() || self.popout_count(&key) > 0;
        crate::popout::allow_persist(cx);
        self.entries.retain(|e| e.key != key);
        if replacing {
            self.clear_popout_count(&key);
            Self::close_popouts_later(&key, cx);
        }
        let (store, sqlite) = (self.store.clone(), self.sqlite.clone());
        let (codec, parser, name) = (
            factory.ext_codec(),
            factory.content_parser(),
            factory.display_name().to_string(),
        );
        let encoder = factory.encoder();
        let p = provider.clone();
        let ledger = self.send_ledger.clone();
        let session = cx.new(|cx| {
            let mut s = match sqlite {
                Some(db) => WorkspaceSession::new_sqlite(p, db, codec, cx),
                None => WorkspaceSession::new(p, store, cx),
            };
            s.set_content(parser, name);
            s.set_encoder(encoder);
            s.set_send_ledger(ledger);
            s
        });
        if let Some(c) = reopen {
            session.update(cx, |s, cx| s.open(c, cx));
        }
        // Overdue local schedules are asked about whichever workspace is shown,
        // and the cross-workspace views read every session: tell them when the
        // lists they show may have changed (not for each message).
        let late_key = key.clone();
        cx.subscribe(
            &session,
            move |this, _, ev: &crate::session::SessionEvent, cx| {
                use crate::session::SessionEvent as E;
                if matches!(ev, E::Conversations) {
                    this.check_rename(&late_key, cx);
                }
                match ev {
                    E::LatePrompt => cx.emit(WorkspacesEvent::LatePrompt(late_key.clone())),
                    E::Conversations
                    | E::Scheduled
                    | E::Members
                    | E::Lean
                    | E::Saved
                    | E::Activity => cx.notify(),
                    _ => {}
                }
            },
        )
        .detach();
        self.registry.set_running(&key, true);
        let name = session.read(cx).state().name.clone();
        self.entries.push(Entry {
            name,
            key: key.clone(),
            session,
            provider,
            timer: None,
            later_previews: PreviewCache::default(),
        });
        if self.active.is_none() {
            self.active = Some(key.clone());
        }
        self.fill_unset();
        for id in self
            .windows
            .iter()
            .filter(|w| w.workspace.as_ref() == Some(&key))
            .map(|w| w.handle.window_id())
            .collect::<Vec<_>>()
        {
            crate::media::bind_window(cx, id, &key);
        }
        // A new session has a new provider: replace the cache of a workspace
        // that is shown (active, in a main window or in a pop-out).
        if self.active.as_ref() == Some(&key) || self.window_showing(&key).is_some() {
            self.install_media(&key, true, cx);
            if let Some(a) = self.active.clone() {
                self.activate_media(&a, cx);
            }
        } else if crate::media::installed(&key, cx) {
            self.install_media(&key, true, cx);
        }
        self.refresh_timer(&key, cx);
        // Before `process_pending`: a queued link opens in the window, which
        // must already show this session.
        cx.emit(WorkspacesEvent::Changed);
        crate::tray::Tray::request(cx);
        self.process_pending(cx, self.start_outstanding == 0);
        cx.spawn(async move |_, cx| {
            let _ = cx.update(crate::popout::restore_pending);
        })
        .detach();
        cx.notify();
    }

    fn target_workspace(url: &str) -> Option<WorkspaceKey> {
        match crate::links::parse_parla_url(url)? {
            crate::links::ParlaLink::Conversation { ws, .. }
            | crate::links::ParlaLink::Thread { ws, .. } => Some(ws),
            crate::links::ParlaLink::Open { .. } => None,
        }
    }

    /// Queues an inbound link so it opens once the workspace session it needs is
    /// ready. Links that can be resolved now are emitted as [`WorkspacesEvent::OpenLink`].
    /// When all saved workspaces have started, https permalinks that match no
    /// signed-in workspace fall back to the browser; other unresolvable links are dropped.
    pub fn queue_link(&mut self, url: String, cx: &mut Context<Self>) {
        self.pending_links.push(url);
        self.process_pending(cx, self.start_outstanding == 0);
    }

    /// True while links must wait for workspaces that have not started yet.
    pub fn is_starting(&self) -> bool {
        self.start_outstanding > 0
    }

    fn process_pending(&mut self, cx: &mut Context<Self>, all_done: bool) {
        if self.pending_links.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_links);
        let mut keep = Vec::new();
        for url in pending {
            let resolved = crate::links::resolve_url_with(&url, Some(self), cx);
            match resolved {
                crate::links::ResolvedLink::Jump { .. }
                | crate::links::ResolvedLink::OpenThread { .. } => {
                    cx.emit(WorkspacesEvent::OpenLink(url));
                }
                crate::links::ResolvedLink::OpenBrowser(u) => {
                    if all_done {
                        cx.open_url(&u);
                    } else {
                        // A permalink may match a workspace that has not started yet.
                        keep.push(url);
                    }
                }
                crate::links::ResolvedLink::Ignored => {
                    if all_done {
                        // A workspace-specific link for a workspace that never signed in.
                    } else {
                        let waiting = Self::target_workspace(&url)
                            .map(|ws| self.accounts.iter().any(|a| a.key == ws))
                            .unwrap_or(true);
                        if waiting {
                            keep.push(url);
                        }
                    }
                }
            }
        }
        self.pending_links = keep;
    }

    /// Installs the image cache of `key`; `replace` swaps an existing one
    /// (a new provider), else an existing one is kept with its decoded images.
    fn install_media(&self, key: &WorkspaceKey, replace: bool, cx: &mut App) {
        if !replace && crate::media::installed(key, cx) {
            return;
        }
        let Some(e) = self.entries.iter().find(|e| &e.key == key) else {
            return;
        };
        let mb = e.session.read(cx).settings(cx).performance.image_cache_mb;
        let cache = self
            .dirs
            .as_ref()
            .map_or_else(settings::paths::cache_dir, |d| d.cache.clone());
        crate::media::install(cx, e.provider.clone(), key, &cache, mb);
    }

    /// Makes `key`'s image cache the one windows without a binding (the main
    /// window) read; drops the caches no window shows.
    fn activate_media(&self, key: &WorkspaceKey, cx: &mut App) {
        let mb = self
            .entries
            .iter()
            .find(|e| &e.key == key)
            .map(|e| e.session.read(cx).settings(cx).performance.image_cache_mb);
        let mb = mb.unwrap_or(settings::PerformanceSettings::default().image_cache_mb);
        crate::media::activate(cx, Some(key), mb);
    }

    /// A pop-out of `key` opened in `window`: it loads images through `key`'s
    /// cache (installed if missing), whichever workspace is active.
    pub fn bind_media_window(&self, key: &WorkspaceKey, window: gpui::WindowId, cx: &mut App) {
        self.install_media(key, false, cx);
        crate::media::bind_window(cx, window, key);
    }

    /// Shows `key` in the main window that shows it already, else in the one
    /// in front (a notification, the tray, a link), and brings that window
    /// forward: cancels its lean timer, wakes it if it was lean, and starts
    /// the timer of the one it replaces.
    pub fn activate(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        self.activate_in(None, key, cx);
    }

    /// Why main window `id` shows its workspace, once per switch.
    pub(crate) fn take_opening(&mut self, id: gpui::WindowId) -> Opening {
        let window = self.window_index(id).map(|i| &mut self.windows[i]);
        window
            .map(|w| std::mem::take(&mut w.opening))
            .unwrap_or_default()
    }

    /// Shows `key` in main window `window` (its rail, `cmd-1`..`9`); when
    /// another main window shows `key` already, that window comes forward
    /// instead and `window` keeps its workspace. `None`: as [`Self::activate`].
    pub fn activate_in(
        &mut self,
        window: Option<gpui::WindowId>,
        key: &WorkspaceKey,
        cx: &mut Context<Self>,
    ) {
        self.activate_for(window, key, Opening::Workspace, cx);
    }

    /// [`Self::activate_in`] for what `opening` says.
    pub fn activate_for(
        &mut self,
        window: Option<gpui::WindowId>,
        key: &WorkspaceKey,
        opening: Opening,
        cx: &mut Context<Self>,
    ) {
        if !self.accounts.iter().any(|a| &a.key == key) && self.session(key).is_none() {
            return;
        }
        if self.windows.is_empty() {
            return self.activate_alone(key, cx);
        }
        let target = window.and_then(|id| self.window_index(id));
        let showing = target
            .filter(|t| self.windows[*t].shows(key))
            .or_else(|| self.windows.iter().position(|w| w.shows(key)));
        let i = match (target, showing) {
            (Some(t), Some(s)) if t != s => {
                // Open in another window: bring that one forward.
                let handle = self.windows[s].handle;
                self.window_focused(handle.window_id(), cx);
                Self::raise_later(handle, cx);
                return;
            }
            (Some(t), _) => t,
            (None, Some(s)) => s,
            (None, None) => 0,
        };
        self.windows[i].opening = opening;
        self.show_at(i, key, window.is_none(), cx);
    }

    /// Main window `id` shows `key` because the focused pane does: unlike a
    /// rail click, another window showing `key` does not matter.
    pub(crate) fn show_in_window(
        &mut self,
        id: gpui::WindowId,
        key: &WorkspaceKey,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.window_index(id)
            && self.windows[i].workspace.as_ref() != Some(key)
        {
            self.show_at(i, key, false, cx);
        }
    }

    /// The panes of main window `id` show `panes` (empty when not split).
    /// Every workspace in them is looked at while the window is presented.
    pub(crate) fn set_panes(
        &mut self,
        id: gpui::WindowId,
        panes: Vec<(WorkspaceKey, Option<ConversationId>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.window_index(id) else {
            return;
        };
        if self.windows[i].panes == panes {
            return;
        }
        let mut keys: Vec<WorkspaceKey> = panes.iter().map(|(k, _)| k.clone()).collect();
        let old = std::mem::replace(&mut self.windows[i].panes, panes);
        for k in &keys {
            self.install_media(k, false, cx);
        }
        crate::media::hold(cx, id, &keys);
        keys.extend(old.into_iter().map(|(k, _)| k));
        keys.dedup();
        for k in keys {
            self.refresh_timer(&k, cx);
        }
    }

    /// The frontmost main window with a pane that shows `c` of `key`.
    pub(crate) fn pane_window(
        &self,
        key: &WorkspaceKey,
        c: &ConversationId,
    ) -> Option<gpui::AnyWindowHandle> {
        self.windows
            .iter()
            .find(|w| {
                w.panes
                    .iter()
                    .any(|(k, shown)| k == key && shown.as_ref() == Some(c))
            })
            .map(|w| w.handle)
    }

    fn show_at(&mut self, i: usize, key: &WorkspaceKey, raise: bool, cx: &mut Context<Self>) {
        let handle = self.windows[i].handle;
        let previous = self.windows[i].workspace.replace(key.clone());
        let changed = previous.as_ref() != Some(key);
        let previous_gone = previous
            .clone()
            .filter(|p| p != key && !self.windows[i].panes.iter().any(|(k, _)| k == p));
        self.window_focused(handle.window_id(), cx);
        self.active = Some(key.clone());
        if let Some(prev) = previous.filter(|p| p != key) {
            self.refresh_timer(&prev, cx);
        }
        // Still on screen in another pane: its viewers stay.
        if let Some(prev) = previous_gone {
            // The viewers show files of the workspace the window left: they
            // never carry over to another one.
            crate::media_viewer::close_for(&prev, cx);
            crate::code_viewer::close_for(&prev, cx);
            crate::list_viewer::close_for(&prev, cx);
            crate::canvas_viewer::close_for(&prev, cx);
        }
        self.refresh_timer(key, cx);
        if changed {
            self.show_media(key, handle.window_id(), cx);
        }
        if raise && self.windows.len() > 1 {
            Self::raise_later(handle, cx);
        }
        self.write_active(key, cx);
        cx.emit(WorkspacesEvent::Activated(
            key.clone(),
            Some(handle.window_id()),
        ));
        self.changed(cx);
    }

    /// Brings main window `handle` forward once the current update is done
    /// (it may be the window being updated).
    fn raise_later(handle: gpui::AnyWindowHandle, cx: &mut Context<Self>) {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        });
    }

    /// [`Self::activate`] with no main window (headless, tests).
    fn activate_alone(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        let previous = self.active.replace(key.clone());
        let changed = previous.as_ref() != Some(key);
        if let Some(prev) = previous.filter(|p| p != key) {
            self.refresh_timer(&prev, cx);
        }
        self.refresh_timer(key, cx);
        // The previous workspace's cache goes (with its decoded images)
        // unless a pop-out still shows it.
        if changed {
            // The viewer shows another workspace's files: it never carries over.
            crate::media_viewer::close(cx);
            crate::code_viewer::close(cx);
            crate::list_viewer::close(cx);
            crate::canvas_viewer::close(cx);
            self.install_media(key, false, cx);
            self.activate_media(key, cx);
        }
        self.write_active(key, cx);
        cx.emit(WorkspacesEvent::Activated(key.clone(), None));
        self.changed(cx);
    }

    /// Whether [`Workspaces::start_all`] ran.
    pub fn is_started(&self) -> bool {
        self.started
    }

    /// Headless mode: no window, so no workspace is looked at and each one is
    /// lean as soon as it starts. Leaving it behaves like a window shown.
    pub fn set_headless(&mut self, headless: bool, cx: &mut Context<Self>) {
        if self.headless == headless {
            return;
        }
        self.headless = headless;
        if headless {
            self.window_visible = false;
            self.refresh_all(cx);
        } else {
            self.window_visible = false;
            self.set_window_visible(true, cx);
        }
    }

    /// Every main window was hidden or shown. While hidden, even the active
    /// workspace is not looked at, so its lean timer runs.
    pub fn set_window_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let same = self.windows.iter().all(|w| w.visible == visible);
        if self.window_visible == visible && same {
            return;
        }
        self.window_visible = visible;
        for w in &mut self.windows {
            w.visible = visible;
        }
        self.refresh_all(cx);
    }

    pub fn popout_count(&self, key: &WorkspaceKey) -> usize {
        self.popouts.get(key).copied().unwrap_or(0)
    }

    pub fn clear_popout_count(&mut self, key: &WorkspaceKey) {
        self.popouts.remove(key);
    }

    pub fn clear_all_popout_counts(&mut self) {
        self.popouts.clear();
    }

    pub fn popout_opened(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        *self.popouts.entry(key.clone()).or_insert(0) += 1;
        self.refresh_timer(key, cx);
        cx.notify();
    }

    pub fn popout_closed(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        if let Some(n) = self.popouts.get_mut(key) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.popouts.remove(key);
            }
        }
        self.refresh_timer(key, cx);
        cx.notify();
    }

    /// Announces a change that shows in the window, the rail and the tray.
    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(WorkspacesEvent::Changed);
        crate::tray::Tray::request(cx);
        cx.notify();
    }

    /// Closes the pop-outs of `key` once the current update is done.
    fn close_popouts_later(key: &WorkspaceKey, cx: &mut Context<Self>) {
        let k = key.clone();
        cx.spawn(async move |_, cx| {
            cx.update(|cx| crate::popout::close_workspace(&k, cx));
        })
        .detach();
    }

    /// Locks or unlocks every workspace (the idle lock). Locked, each one
    /// goes lean at once and nothing wakes it; unlocked, the one looked at
    /// wakes (reopening its store) and the others start their lean timers.
    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.locked == locked {
            return;
        }
        self.locked = locked;
        self.refresh_all(cx);
        if !locked {
            for (provider, factory) in std::mem::take(&mut self.deferred) {
                self.open_session(provider, factory, cx);
            }
        }
        cx.emit(WorkspacesEvent::Changed);
        cx.notify();
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Whether every workspace has started and loaded its store, with no
    /// reopen in flight: the idle lock waits for this, so it never closes a
    /// store half loaded.
    pub fn ready_to_lock(&self, cx: &App) -> bool {
        self.started
            && self.start_outstanding == 0
            && self.entries.iter().all(|e| {
                let s = e.session.read(cx);
                s.sync_progress().store_ready && !s.store_busy()
            })
    }

    /// The workspaces whose encrypted store works, whose keys Unlock reads
    /// again before reopening anything.
    pub fn open_store_keys(&self, cx: &App) -> Vec<WorkspaceKey> {
        if self.sqlite.is_none() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter(|e| e.session.read(cx).store_health() == crate::session::StoreHealth::Ok)
            .map(|e| e.key.clone())
            .collect()
    }

    /// Presented main windows that show `key`, plus its pop-outs, keep it
    /// out of lean mode. Without main windows "the" window counts as one
    /// showing the active workspace.
    fn is_looked_at(&self, key: &WorkspaceKey) -> bool {
        let shown = if self.windows.is_empty() {
            self.window_visible && self.active.as_ref() == Some(key)
        } else {
            self.windows.iter().any(|w| w.visible && w.shows(key))
        };
        !self.locked && (shown || self.popout_count(key) > 0)
    }

    /// Starts the one-shot lean timer for a workspace nobody looks at, or
    /// cancels it and wakes the workspace when it is looked at again.
    fn refresh_timer(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        let looked_at = self.is_looked_at(key);
        let Some(i) = self.entries.iter().position(|e| &e.key == key) else {
            return;
        };
        if looked_at {
            self.entries[i].timer = None;
            let session = self.entries[i].session.clone();
            session.update(cx, |s, cx| s.set_lean(false, cx));
            return;
        }
        let session = self.entries[i].session.clone();
        if self.headless || self.locked {
            self.entries[i].timer = None;
            session.update(cx, |s, cx| s.set_lean(true, cx));
            return;
        }
        if self.entries[i].timer.is_some() || session.read(cx).is_lean() {
            return;
        }
        let after = Duration::from_secs(
            u64::from(session.read(cx).settings(cx).performance.lean_after_minutes) * 60,
        );
        let k = key.clone();
        self.entries[i].timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            this.update(cx, |w, cx| w.go_lean(&k, cx)).ok();
        }));
    }

    fn go_lean(&mut self, key: &WorkspaceKey, cx: &mut Context<Self>) {
        let Some(e) = self.entries.iter_mut().find(|e| &e.key == key) else {
            return;
        };
        e.timer = None;
        e.session.clone().update(cx, |s, cx| s.set_lean(true, cx));
        self.changed(cx);
    }

    fn bump_start_gen(&mut self, key: &WorkspaceKey) -> u64 {
        let g = self.start_gen.entry(key.clone()).or_insert(0);
        *g += 1;
        *g
    }

    /// Stops the session of `key` and forgets it (timer, running flag).
    fn stop(&mut self, key: &WorkspaceKey, cx: &mut App) {
        self.bump_start_gen(key);
        self.start_errors.remove(key);
        self.entries.retain(|e| &e.key != key);
        // Removed or signed out (a re-sign-in replaces the session without
        // stopping it): its queued sends can never be told apart from sent.
        self.send_ledger.forget_workspace(key);
        crate::media::remove(cx, key);
        self.deferred.retain(|(p, _)| p.workspace() != key);
        self.registry.set_running(key, false);
        if let Some(n) = cx
            .try_global::<crate::notifications::Notifications>()
            .cloned()
        {
            n.forget(key, cx);
        }
    }

    fn next_active(&mut self, gone: &WorkspaceKey, cx: &mut Context<Self>) {
        if !self.windows.is_empty() {
            return self.replace_shown(gone, cx);
        }
        if self.active.as_ref() != Some(gone) {
            return;
        }
        let next = self
            .accounts
            .iter()
            .map(|a| a.key.clone())
            .find(|k| k != gone);
        match next {
            Some(k) => self.activate(&k, cx),
            None => self.active = None,
        }
    }

    /// Each main window that showed `gone` shows a workspace no window shows
    /// (else any other one, else none).
    fn replace_shown(&mut self, gone: &WorkspaceKey, cx: &mut Context<Self>) {
        let ids: Vec<gpui::WindowId> = self
            .windows
            .iter()
            .filter(|w| w.workspace.as_ref() == Some(gone))
            .map(|w| w.handle.window_id())
            .collect();
        for id in ids {
            let next = self.next_unshown().filter(|k| k != gone).or_else(|| {
                self.accounts
                    .iter()
                    .map(|a| a.key.clone())
                    .find(|k| k != gone)
            });
            let Some(i) = self.window_index(id) else {
                continue;
            };
            match next {
                Some(k) => {
                    self.windows[i].workspace = Some(k.clone());
                    self.refresh_timer(&k, cx);
                    self.show_media(&k, id, cx);
                    cx.emit(WorkspacesEvent::Activated(k, Some(id)));
                }
                None => self.windows[i].workspace = None,
            }
        }
        if self.active.as_ref() == Some(gone) || self.active.is_none() {
            self.active = self.windows.first().and_then(|w| w.workspace.clone());
            if let Some(k) = self.active.clone() {
                self.write_active(&k, cx);
            }
        }
    }

    /// Lists the accounts that exist after a removal and starts those of
    /// `kept` that are still among them: a workspace that could not be removed
    /// is usable again, and can be removed again.
    fn after_removal(&mut self, kept: &[WorkspaceKey], cx: &mut Context<Self>) {
        self.accounts = self.registry.account_infos();
        let kept: Vec<WorkspaceKey> = kept
            .iter()
            .filter(|k| self.accounts.iter().any(|a| &a.key == *k))
            // Added again meanwhile: it runs already.
            .filter(|k| self.session(k).is_none())
            .cloned()
            .collect();
        if let Some(first) = kept.first()
            && self.active.is_none()
        {
            cx.emit(WorkspacesEvent::Restored);
            self.activate(first, cx);
            self.fill_unset();
        }
        for key in kept {
            self.start(key, cx);
        }
        self.changed(cx);
    }

    /// `workspace::RemoveWorkspace`: stops the session, then deletes the
    /// stored sign-in, the database and its key, the account row and the media
    /// cache, in that order. A sign-in that cannot be deleted stops it there:
    /// the workspace keeps its data and starts again. The workspace's settings
    /// file stays (user-authored). Safe to repeat after a failure part way.
    pub fn remove(
        &mut self,
        key: &WorkspaceKey,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), RemoveError>> {
        // First, and kept withdrawn if a later step fails: running AI work
        // stops sending the workspace, and adding it again starts off.
        forget_opt_in(key, cx);
        self.stop(key, cx);
        self.clear_popout_count(key);
        Self::close_popouts_later(key, cx);
        let (registry, sqlite) = (self.registry.clone(), self.sqlite.clone());
        let cache = self.dirs.as_ref().map(|d| d.cache.clone());
        let key = key.clone();
        self.accounts.retain(|a| a.key != key);
        self.next_active(&key, cx);
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = async {
                registry.remove_workspace_opt(&key, sqlite.as_ref()).await?;
                if let Some(db) = &sqlite {
                    // Its audit rows go too; `Closed` when `app.db` is not open.
                    let _ = db.app().audit_forget_workspace(&key).await;
                }
                if let Some(cache) = cache {
                    let k = key.clone();
                    let r = cx
                        .background_executor()
                        .spawn(async move { remove_workspace_media(&cache, &k) })
                        .await;
                    r.map_err(|e| RemoveError::Provider(ProviderError::Other(e.to_string())))?;
                }
                Ok(())
            }
            .await;
            // Also after a failure: the account may still exist and must be listed.
            this.update(cx, |w, cx| w.after_removal(&[key], cx)).ok();
            result
        })
    }

    /// `app::DeleteAllData`: removes every workspace, the app database and its
    /// key, the app's own secrets (AI server keys), every plugin's secrets,
    /// the installed plugins, then deletes the data and cache dirs. The
    /// settings, keymap and themes stay. When a workspace cannot be removed the
    /// others still are, and only that one stays, with the app's own data.
    pub fn delete_all(&mut self, cx: &mut Context<Self>) -> Task<Result<(), RemoveError>> {
        self.delete_all_with(false, cx)
    }

    /// [`Self::delete_all`]; with `settings` it also deletes the settings,
    /// keymap and themes from the config dir.
    pub fn delete_all_with(
        &mut self,
        settings: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), RemoveError>> {
        let config = crate::app_state::config_paths(cx);
        let keys: Vec<WorkspaceKey> = self
            .registry
            .accounts()
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        for k in &keys {
            self.stop(k, cx);
        }
        self.entries.clear();
        self.active = None;
        for w in &mut self.windows {
            w.workspace = None;
        }
        self.clear_all_popout_counts();
        cx.spawn(async move |_, cx| {
            cx.update(|cx| crate::popout::close_all(cx, false));
        })
        .detach();
        let (registry, sqlite) = (self.registry.clone(), self.sqlite.clone());
        let dirs = self.dirs.clone();
        let app_secrets = cx.try_global::<crate::secret_store::AppSecrets>().cloned();
        // Every plugin's secrets, through its key index; the ids are read
        // now, before the plugins folder goes.
        let plugin_secrets = cx
            .try_global::<crate::plugins::PluginSecretsHandle>()
            .map(|h| h.0.clone());
        let plugin_ids = if plugin_secrets.is_some() {
            let in_settings = cx
                .try_global::<settings::SettingsStore>()
                .map(|s| {
                    s.current()
                        .plugins
                        .entries
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            crate::removal::plugin_ids(config.as_ref(), in_settings)
        } else {
            Vec::new()
        };
        self.changed(cx);
        cx.spawn(async move |this, cx| {
            let result = async {
                // One that cannot be removed does not keep the others; it stops
                // the rest, so its data stays and this can be run again.
                let mut refused = None;
                for k in &keys {
                    if let Err(e) = registry.remove_workspace_opt(k, sqlite.as_ref()).await {
                        refused.get_or_insert(e);
                    }
                }
                if let Some(e) = refused {
                    return Err(e);
                }
                if let Some(db) = &sqlite {
                    db.remove_app()
                        .await
                        .map_err(|e| RemoveError::Provider(ProviderError::Other(e.to_string())))?;
                }
                // The app's own secrets (AI server keys), before the data
                // dir that holds the debug build's file.
                if let Some(secrets) = &app_secrets {
                    secrets.remove_all().await.map_err(|e| {
                        RemoveError::Provider(ProviderError::Other(format!("{e:?}")))
                    })?;
                }
                if let Some(secrets) = &plugin_secrets {
                    for id in &plugin_ids {
                        secrets
                            .remove_all(id)
                            .await
                            .map_err(|e| RemoveError::Provider(ProviderError::Other(e)))?;
                    }
                }
                if dirs.is_some() || config.is_some() {
                    let r = cx
                        .background_executor()
                        .spawn(async move {
                            if let Some(config) = &config {
                                crate::removal::remove_config(config, settings)?;
                            }
                            if let Some(dirs) = dirs {
                                remove_dir_all_checked(&dirs.data)?;
                                remove_dir_all_checked(&dirs.cache)?;
                            }
                            Ok::<(), std::io::Error>(())
                        })
                        .await;
                    r.map_err(|e| RemoveError::Provider(ProviderError::Other(e.to_string())))?;
                }
                Ok(())
            }
            .await;
            // Also after a failure: accounts that survived must stay listed.
            this.update(cx, |w, cx| w.after_removal(&keys, cx)).ok();
            result
        })
    }

    fn state_path(&self) -> Option<PathBuf> {
        self.dirs.as_ref().map(|d| d.data.join(STATE_FILE))
    }

    fn read_active(&self) -> Option<WorkspaceKey> {
        let text = std::fs::read_to_string(self.state_path()?).ok()?;
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let a = v.get("active")?;
        Some(WorkspaceKey::new(
            a.get("provider")?.as_str()?,
            a.get("id")?.as_str()?,
        ))
    }

    /// Remembers the active workspace across restarts (non-secret).
    fn write_active(&self, key: &WorkspaceKey, cx: &mut App) {
        let Some(path) = self.state_path() else {
            return;
        };
        let body = serde_json::json!({
            "active": { "provider": key.provider.0, "id": key.id.0 }
        })
        .to_string();
        use std::sync::atomic::Ordering;
        let writes = self.active_writes.clone();
        let ticket = writes.0.fetch_add(1, Ordering::SeqCst) + 1;
        cx.background_executor()
            .spawn(async move {
                // One write at a time; a write overtaken by a newer switch is skipped.
                let _guard = writes.1.lock().unwrap_or_else(|e| e.into_inner());
                if writes.0.load(Ordering::SeqCst) != ticket {
                    return;
                }
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let tmp = path.with_extension("json.tmp");
                if std::fs::write(&tmp, body).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            })
            .detach();
    }
}

/// Most characters of a held mention shown in a row.
const MENTION_CHARS: usize = 200;

/// Newest unread messages previewed under an "All unreads" row.
const UNREAD_PREVIEWS: usize = 6;

impl Workspaces {
    /// Every started workspace's name tag and session, in start order (the
    /// cross-workspace catch-up).
    pub(crate) fn tagged_sessions(
        &self,
        cx: &App,
    ) -> Vec<(WorkspaceTag, Entity<WorkspaceSession>)> {
        self.entries
            .iter()
            .map(|e| (self.tag(&e.key, cx), e.session.clone()))
            .collect()
    }

    /// Name and accent of a workspace, for the rows of the cross-workspace views.
    fn tag(&self, key: &WorkspaceKey, cx: &App) -> WorkspaceTag {
        let name = self
            .accounts
            .iter()
            .find(|a| &a.key == key)
            .map(|a| a.name.to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| key.id.0.clone());
        let accent = cx.try_global::<settings::SettingsStore>().and_then(|s| {
            s.for_workspace(key)
                .accent
                .as_deref()
                .and_then(components::rail::parse_accent)
        });
        WorkspaceTag {
            key: key.clone(),
            name: name.into(),
            accent,
        }
    }

    /// Key, name, mentions, unread conversations (muted ones left out) and
    /// "session expired" of each started workspace in start order, for the
    /// tray menu.
    pub fn tray_rows(&self, cx: &App) -> Vec<(WorkspaceKey, SharedString, u32, u32, bool)> {
        self.entries
            .iter()
            .map(|e| {
                let state = e.session.read(cx).state();
                let totals = state.totals();
                (
                    e.key.clone(),
                    self.tag(&e.key, cx).name,
                    totals.mentions,
                    totals.conversations,
                    state.session == domain::Session::Expired,
                )
            })
            .collect()
    }

    /// Conversations with unread messages over every started workspace
    /// (muted ones left out), for the tray menu's header.
    pub fn tray_unread(&self, cx: &App) -> u32 {
        self.entries
            .iter()
            .map(|e| e.session.read(cx).state().totals().conversations)
            .sum()
    }

    /// Every started workspace's state, in start order.
    fn states<'a>(&'a self, cx: &'a App) -> Vec<WorkspaceRef<'a>> {
        self.entries
            .iter()
            .map(|e| WorkspaceRef {
                key: &e.key,
                state: e.session.read(cx).state(),
            })
            .collect()
    }

    fn label(&self, key: &WorkspaceKey, c: &domain::ConversationId, cx: &App) -> SharedString {
        self.session(key)
            .map(|s| s.read(cx).label_of(c, cx))
            .unwrap_or_else(|| c.0.to_string())
            .into()
    }

    /// Name and accent of each started workspace, read once per listing.
    fn tags(&self, cx: &App) -> HashMap<WorkspaceKey, WorkspaceTag> {
        self.entries
            .iter()
            .map(|e| (e.key.clone(), self.tag(&e.key, cx)))
            .collect()
    }

    fn unread_item(
        &self,
        r: domain::AggregateRow,
        tags: &HashMap<WorkspaceKey, WorkspaceTag>,
        cx: &App,
    ) -> UnreadItem {
        UnreadItem {
            workspace: tags
                .get(&r.workspace)
                .cloned()
                .unwrap_or_else(|| self.tag(&r.workspace, cx)),
            label: self.label(&r.workspace, &r.conversation, cx),
            conversation: r.conversation,
            kind: r.kind,
            muted: r.muted,
            unread: r.unread,
            mentions: r.mentions,
            latest: r.latest,
            last_read: r.last_read,
        }
    }

    /// The newest held unread messages of `c`, as preview lines.
    fn preview_lines(
        &self,
        key: &WorkspaceKey,
        c: &domain::ConversationId,
        cx: &App,
    ) -> Vec<components::PreviewLine> {
        use components::TimelineSource as _;
        let Some(session) = self.session(key) else {
            return Vec::new();
        };
        let s = session.read(cx);
        let msgs = domain::unread_previews(s.state(), c, UNREAD_PREVIEWS);
        if msgs.is_empty() {
            return Vec::new();
        }
        let cfg = s.send_later_settings(cx);
        let parser = s.content();
        let l = i18n::gpui::localizer(cx);
        let me = s.state().self_user.as_ref();
        msgs.into_iter()
            .map(|m| {
                let author = m.author.as_ref().and_then(|u| s.state().members.get(u));
                let mut line = components::preview_line(
                    m,
                    author,
                    &*parser,
                    cfg.clock,
                    &cfg.zone,
                    &l,
                    &s.state().user_groups,
                );
                // The line that names the user is drawn on the mention ground.
                line.mention = me.is_some_and(|me| {
                    m.mentions.iter().any(|x| match x {
                        domain::Mention::User(u) => u == me,
                        domain::Mention::Broadcast(_) => true,
                        domain::Mention::Group(_) => false,
                    })
                });
                line
            })
            .collect()
    }

    /// Marks each row's conversation read at its newest message.
    fn mark_rows(&self, rows: Vec<domain::AggregateRow>, cx: &mut App) {
        for r in rows {
            let (Some(ts), Some(session)) = (r.latest, self.session(&r.workspace)) else {
                continue;
            };
            let c = r.conversation;
            session.update(cx, |s, cx| {
                s.apply(
                    Input::MarkRead {
                        conversation: c,
                        ts,
                    },
                    cx,
                )
            });
        }
    }
}

impl AggregateSource for Workspaces {
    fn unreads(&self, cx: &App) -> Vec<UnreadItem> {
        let tags = self.tags(cx);
        all_unreads(self.states(cx))
            .into_iter()
            .map(|r| self.unread_item(r, &tags, cx))
            .collect()
    }

    fn mentions(&self, cx: &App) -> Vec<MentionItem> {
        let tags = self.tags(cx);
        all_mentions(self.states(cx))
            .into_iter()
            .map(|(r, ids)| {
                let state = self.session(&r.workspace).map(|s| s.read(cx).state());
                let messages = ids
                    .iter()
                    .filter_map(|id| {
                        let state = state?;
                        let m = state
                            .windows
                            .get(&id.conversation)?
                            .messages()
                            .iter()
                            .find(|m| m.id == *id)?;
                        let author = m
                            .author
                            .as_ref()
                            .and_then(|u| state.members.get(u))
                            .and_then(components::sidebar::best_name)
                            .map(|n| n.to_string())
                            .unwrap_or_default();
                        let text = if m.plain.is_empty() {
                            &m.text
                        } else {
                            &m.plain
                        };
                        // A label-less group token reads as its id; show the handle.
                        let text =
                            domain::resolve_group_text(text, &m.mentions, &state.user_groups);
                        Some(MentionLine {
                            id: id.clone(),
                            author: author.into(),
                            text: text.chars().take(MENTION_CHARS).collect::<String>().into(),
                        })
                    })
                    .collect();
                MentionItem {
                    row: self.unread_item(r, &tags, cx),
                    messages,
                }
            })
            .collect()
    }

    fn scheduled(&self, cx: &App) -> Vec<ScheduledItem> {
        let tags = self.tags(cx);
        all_scheduled(self.states(cx))
            .into_iter()
            .map(|r| ScheduledItem {
                workspace: tags
                    .get(&r.workspace)
                    .cloned()
                    .unwrap_or_else(|| self.tag(&r.workspace, cx)),
                conversation: self.label(&r.workspace, &r.conversation, cx),
                id: r.id,
                text: r.text.to_string().into(),
                post_at: r.post_at,
                local: r.local,
                state: r.state,
            })
            .collect()
    }

    fn mark_read(
        &mut self,
        workspace: &WorkspaceKey,
        conversation: &domain::ConversationId,
        latest: domain::MessageTs,
        cx: &mut App,
    ) {
        if let Some(session) = self.session(workspace) {
            let c = conversation.clone();
            session.update(cx, |s, cx| {
                s.apply(
                    Input::MarkRead {
                        conversation: c,
                        ts: latest,
                    },
                    cx,
                )
            });
        }
    }

    fn unread_count(
        &self,
        workspace: &WorkspaceKey,
        conversation: &domain::ConversationId,
        cx: &App,
    ) -> Option<domain::HeldUnread> {
        domain::held_unread(self.session(workspace)?.read(cx).state(), conversation)
    }

    fn previews(
        &self,
        workspace: &WorkspaceKey,
        conversation: &domain::ConversationId,
        cx: &App,
    ) -> Vec<components::PreviewLine> {
        self.preview_lines(workspace, conversation, cx)
    }

    fn later(&self, cx: &App) -> Vec<LaterItem> {
        let mut out = Vec::new();
        for e in &self.entries {
            let s = e.session.read(cx);
            let Some(page) = components::CollectionsSource::saved(s) else {
                continue;
            };
            let tag = self.tag(&e.key, cx);
            for i in &page.items {
                out.push(LaterItem {
                    workspace: tag.clone(),
                    preview: components::preview(s, &i.message, &e.later_previews, cx),
                    conversation: components::CollectionsSource::conversation_label(
                        s,
                        &i.message.conversation,
                        cx,
                    )
                    .into(),
                    saved_at: i.saved_at,
                    due: i.due,
                    done: i.done,
                });
            }
        }
        out
    }

    fn load_later(&mut self, cx: &mut App) {
        for e in &self.entries {
            if e.session.read(cx).state().caps.saved {
                e.session.update(cx, |s, cx| s.apply(Input::OpenSaved, cx));
            }
        }
    }

    fn has_activity(&self, cx: &App) -> bool {
        self.entries
            .iter()
            .any(|e| e.session.read(cx).state().caps.activity)
    }

    fn activity_unread(&self, cx: &App) -> usize {
        self.entries
            .iter()
            .map(|e| e.session.read(cx).state())
            .filter(|s| s.caps.activity)
            .filter_map(|s| s.activity.as_ref())
            .map(|items| items.iter().filter(|i| i.unread).count())
            .sum()
    }

    fn activity(&self, cx: &App) -> Vec<ActivityRow> {
        let tags = self.tags(cx);
        let mut out = Vec::new();
        for e in &self.entries {
            let state = e.session.read(cx).state();
            let Some(items) = state.activity.as_ref().filter(|_| state.caps.activity) else {
                continue;
            };
            let tag = tags
                .get(&e.key)
                .cloned()
                .unwrap_or_else(|| self.tag(&e.key, cx));
            for it in items {
                let actor = it
                    .actor
                    .as_ref()
                    .and_then(|u| state.members.get(u))
                    .and_then(components::sidebar::best_name)
                    .map(|n| SharedString::from(n.to_string()));
                // The text of the message, when it is held.
                let text = it.message.as_ref().and_then(|id| {
                    let m = state
                        .windows
                        .get(&id.conversation)?
                        .messages()
                        .iter()
                        .find(|m| m.id == *id)?;
                    let text = if m.plain.is_empty() {
                        &m.text
                    } else {
                        &m.plain
                    };
                    let text = domain::resolve_group_text(text, &m.mentions, &state.user_groups);
                    let text: String = text.chars().take(MENTION_CHARS).collect();
                    (!text.is_empty()).then(|| SharedString::from(text))
                });
                out.push(ActivityRow {
                    workspace: tag.clone(),
                    key: it.key.clone(),
                    kind: it.kind,
                    unread: it.unread,
                    at: components::message_row::secs(&it.at).unwrap_or(0),
                    conversation: self.label(&e.key, &it.conversation, cx),
                    actor,
                    reaction: it
                        .reaction
                        .as_ref()
                        .map(|r| SharedString::from(r.to_string())),
                    text,
                    count: it.count,
                    target: match (&it.thread, &it.message) {
                        // In or about a thread: open the thread at its root.
                        (Some(root), _) => components::AggregateTarget::Thread(domain::MessageId {
                            conversation: it.conversation.clone(),
                            ts: root.clone(),
                        }),
                        (None, Some(id)) => components::AggregateTarget::Message(id.clone()),
                        (None, None) => {
                            components::AggregateTarget::Conversation(it.conversation.clone())
                        }
                    },
                });
            }
        }
        out
    }

    fn load_activity(&mut self, cx: &mut App) {
        for e in &self.entries {
            if e.session.read(cx).state().caps.activity {
                e.session
                    .update(cx, |s, cx| s.apply(Input::OpenActivity, cx));
            }
        }
    }

    fn mark_activity_read(&mut self, workspace: &WorkspaceKey, key: &Arc<str>, cx: &mut App) {
        if let Some(session) = self.session(workspace) {
            let key = key.clone();
            session.update(cx, |s, cx| s.apply(Input::MarkActivityRead { key }, cx));
        }
    }

    fn mark_all_read(&mut self, cx: &mut App) {
        let rows = all_unreads(self.states(cx));
        self.mark_rows(rows, cx);
    }

    fn config(&self, cx: &App) -> SendLaterConfig {
        match self.active_session() {
            Some(s) => s.read(cx).send_later_settings(cx),
            None => SendLaterConfig {
                presets: Vec::new(),
                zone: domain::schedule_zone(None, None),
                clock: settings::Clock::H24,
                server: false,
            },
        }
    }
}
