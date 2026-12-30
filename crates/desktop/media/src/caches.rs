//! One [`ImageCache`] per workspace, and which workspace each window shows.
//!
//! A cache fetches through one workspace's provider and writes to that
//! workspace's disk folder, so a view must read the cache of the workspace it
//! renders. Windows bound with [`ImageCaches::bind_window`] (pop-outs) read
//! their workspace's cache; every other window reads the active workspace's.
//! Tests and the visual stage that set a plain [`ImageCache`] global still
//! work: without a registry entry that global is used.
//!
//! Memory: the caches share one decoded-bytes budget (the `image_cache_mb`
//! setting). The app keeps a cache only for the active workspace and the
//! workspaces a window is bound to, so the count is bounded by the open
//! windows and signed-in workspaces.

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use web_time::Instant;

use gpui::{App, BorrowAppContext as _, DrawScope, Global, WindowId};
use settings::WorkspaceKey;

use super::cache::{ImageCache, Reclaim};

/// The per-workspace image caches (a global).
pub struct ImageCaches {
    caches: Vec<(WorkspaceKey, ImageCache)>,
    active: Option<WorkspaceKey>,
    windows: Vec<(WindowId, WorkspaceKey)>,
    /// Decoded bytes shared by every cache.
    budget: usize,
    /// The animation wake-up grid shared by every window, whichever cache
    /// its GIFs come from (see `wake_after`): one pending redraw at a time.
    epoch: Option<Instant>,
    wake: Option<Instant>,
    /// What the panes of each split window show.
    held: Vec<(WindowId, WorkspaceKey)>,
    /// The draw scope of each window with parts drawn as a workspace's
    /// ([`crate::scoped`]): the workspace while such a part is drawn.
    scopes: Vec<(WindowId, WeakScope)>,
}

type WeakScope = Weak<RefCell<Option<Rc<dyn Any>>>>;

impl Global for ImageCaches {}

impl ImageCaches {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            caches: Vec::new(),
            active: None,
            held: Vec::new(),
            scopes: Vec::new(),
            windows: Vec::new(),
            budget: budget_bytes,
            epoch: None,
            wake: None,
        }
    }

    /// Adds `cache` for `ws`, replacing (and dropping) the one it had.
    pub fn insert(&mut self, ws: WorkspaceKey, cache: ImageCache) {
        match self.caches.iter_mut().find(|(k, _)| *k == ws) {
            Some(slot) => slot.1 = cache,
            None => self.caches.push((ws, cache)),
        }
    }

    pub fn contains(&self, ws: &WorkspaceKey) -> bool {
        self.caches.iter().any(|(k, _)| k == ws)
    }

    /// Drops the cache of `ws` (sign-out, removal).
    pub fn remove(&mut self, ws: &WorkspaceKey) {
        self.caches.retain(|(k, _)| k != ws);
    }

    /// The workspace that windows without a binding show.
    pub fn set_active(&mut self, ws: Option<WorkspaceKey>) {
        self.active = ws;
    }

    pub fn active(&self) -> Option<&WorkspaceKey> {
        self.active.as_ref()
    }

    /// The shared decoded-bytes budget.
    pub fn set_budget(&mut self, budget_bytes: usize) {
        self.budget = budget_bytes;
    }

    /// `window` shows workspace `ws`: its images load from `ws`'s cache.
    pub fn bind_window(&mut self, window: WindowId, ws: WorkspaceKey) {
        match self.windows.iter_mut().find(|(w, _)| *w == window) {
            Some(slot) => slot.1 = ws,
            None => self.windows.push((window, ws)),
        }
    }

    /// The panes of `window` show `workspaces` beside the one it is bound to.
    pub fn hold(&mut self, window: WindowId, workspaces: &[WorkspaceKey]) {
        self.held.retain(|(w, _)| *w != window);
        self.held
            .extend(workspaces.iter().map(|k| (window, k.clone())));
    }

    /// `window` closed (or shows the active workspace again).
    pub fn unbind_window(&mut self, window: WindowId) {
        self.held.retain(|(w, _)| *w != window);
        self.windows.retain(|(w, _)| *w != window);
    }

    /// Whether the draw scope of `window` is known.
    pub(crate) fn has_scope(&self, window: WindowId) -> bool {
        self.scopes
            .iter()
            .any(|(w, s)| *w == window && s.strong_count() > 0)
    }

    /// Images drawn in `window` resolve to the workspace `scope` holds.
    pub(crate) fn add_scope(&mut self, window: WindowId, scope: &DrawScope) {
        self.scopes.retain(|(_, s)| s.strong_count() > 0);
        self.scopes.push((window, Rc::downgrade(scope)));
    }

    /// The workspace of the part of `window` being drawn, if it says so.
    fn scoped(&self, window: Option<WindowId>) -> Option<Rc<dyn Any>> {
        let (_, scope) = self.scopes.iter().find(|(w, _)| window == Some(*w))?;
        scope.upgrade()?.borrow().clone()
    }

    /// The workspace `window` shows: its binding, else the active one.
    pub fn workspace_for(&self, window: Option<WindowId>) -> Option<&WorkspaceKey> {
        window
            .and_then(|id| self.windows.iter().find(|(w, _)| *w == id))
            .map(|(_, k)| k)
            .or(self.active.as_ref())
    }

    /// Whether a window shows `ws` (bound to it, or it is the active one).
    pub fn in_use(&self, ws: &WorkspaceKey) -> bool {
        self.active.as_ref() == Some(ws)
            || self.windows.iter().chain(&self.held).any(|(_, k)| k == ws)
    }

    /// Drops the caches no window shows.
    pub fn drop_unused(&mut self) {
        let keep: Vec<bool> = self.caches.iter().map(|(k, _)| self.in_use(k)).collect();
        let mut i = 0;
        self.caches.retain(|_| {
            i += 1;
            keep[i - 1]
        });
    }

    /// The cache of `ws`.
    pub fn cache(&self, ws: &WorkspaceKey) -> Option<&ImageCache> {
        self.caches.iter().find(|(k, _)| k == ws).map(|(_, c)| c)
    }

    /// How many caches are live.
    pub fn len(&self) -> usize {
        self.caches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.caches.is_empty()
    }

    /// Decoded bytes held by every cache together.
    pub fn used_bytes(&self) -> usize {
        self.caches.iter().map(|(_, c)| c.used_bytes()).sum()
    }

    fn index_of_workspace(&self, ws: &WorkspaceKey) -> Option<usize> {
        self.caches.iter().position(|(k, _)| k == ws)
    }

    fn index_of_id(&self, id: u64) -> Option<usize> {
        self.caches.iter().position(|(_, c)| c.id() == id)
    }

    /// Keeps the caches together within the shared budget after cache `i`
    /// grew. Each step of [`Reclaim::ORDER`] takes its own least recently used
    /// data first, then the others'. Each cache keeps its newest entry.
    fn rebalance(&mut self, i: usize) {
        let mut total = self.used_bytes();
        for what in Reclaim::ORDER {
            for j in std::iter::once(i).chain((0..self.caches.len()).filter(|&j| j != i)) {
                if total <= self.budget {
                    return;
                }
                total -= self.caches[j].1.reclaim(what, total - self.budget);
            }
        }
    }
}

/// Runs `f` on the app-wide animation wake-up grid: the registry's, else (tests,
/// the visual stage) the plain [`ImageCache`] global's. `None` without either.
pub(crate) fn with_wake_grid<R>(cx: &mut App, f: impl FnOnce(&mut dyn WakeGrid) -> R) -> Option<R> {
    if cx
        .try_global::<ImageCaches>()
        .is_some_and(|r| !r.is_empty())
    {
        return Some(cx.update_global::<ImageCaches, _>(|r, _| f(r)));
    }
    if cx.has_global::<ImageCache>() {
        return Some(cx.update_global::<ImageCache, _>(|c, _| f(c)));
    }
    None
}

/// One pending animation redraw on a shared 100 ms grid.
pub(crate) trait WakeGrid {
    /// Origin of the grid: the first app-clock time asked for.
    fn grid_epoch(&mut self, now: Instant) -> Instant;
    /// Asks for a redraw at `due`; true when the caller must arm a timer.
    fn arm_wake(&mut self, due: Instant) -> bool;
    /// The timer armed for `due` fired; true when the windows should redraw.
    fn take_wake(&mut self, due: Instant) -> bool;
}

impl WakeGrid for ImageCaches {
    fn grid_epoch(&mut self, now: Instant) -> Instant {
        *self.epoch.get_or_insert(now)
    }

    fn arm_wake(&mut self, due: Instant) -> bool {
        match self.wake {
            Some(armed) if armed <= due => false,
            _ => {
                self.wake = Some(due);
                true
            }
        }
    }

    fn take_wake(&mut self, due: Instant) -> bool {
        if self.wake == Some(due) {
            self.wake = None;
            true
        } else {
            false
        }
    }
}

impl WakeGrid for ImageCache {
    fn grid_epoch(&mut self, now: Instant) -> Instant {
        ImageCache::grid_epoch(self, now)
    }

    fn arm_wake(&mut self, due: Instant) -> bool {
        ImageCache::arm_wake(self, due)
    }

    fn take_wake(&mut self, due: Instant) -> bool {
        ImageCache::take_wake(self, due)
    }
}

/// Which cache a lookup resolved to.
enum Slot {
    Registry(usize),
    Global,
}

fn resolve(window: Option<WindowId>, cx: &App) -> Option<Slot> {
    if let Some(r) = cx.try_global::<ImageCaches>() {
        let scope = r.scoped(window);
        let scoped = scope.as_ref().and_then(|s| s.downcast_ref());
        let bound =
            scoped.is_some() || window.is_some_and(|id| r.windows.iter().any(|(w, _)| *w == id));
        if let Some(i) = scoped
            .or_else(|| r.workspace_for(window))
            .and_then(|k| r.index_of_workspace(k))
        {
            return Some(Slot::Registry(i));
        }
        // A window of a workspace without a cache shows no images rather than
        // loading them through another workspace.
        if bound {
            return None;
        }
    }
    cx.has_global::<ImageCache>().then_some(Slot::Global)
}

/// Whether any image cache is installed (images can load at all).
pub fn has_image_cache(cx: &App) -> bool {
    cx.try_global::<ImageCaches>()
        .is_some_and(|r| !r.is_empty())
        || cx.has_global::<ImageCache>()
}

/// The cache of the workspace `window` shows (`None`: the active one).
pub fn image_cache(window: Option<WindowId>, cx: &App) -> Option<&ImageCache> {
    match resolve(window, cx)? {
        Slot::Registry(i) => Some(&cx.global::<ImageCaches>().caches[i].1),
        Slot::Global => Some(cx.global::<ImageCache>()),
    }
}

/// The cache of workspace `ws`, else (no registry) the plain global.
pub fn image_cache_of<'a>(ws: &WorkspaceKey, cx: &'a App) -> Option<&'a ImageCache> {
    match cx.try_global::<ImageCaches>() {
        Some(r) if !r.is_empty() => r.cache(ws),
        _ => cx.try_global::<ImageCache>(),
    }
}

/// Runs `f` on the cache of the workspace `window` shows (`None`: the active
/// one), keeping the shared budget. `None` when there is no such cache.
pub fn with_image_cache<R>(
    window: Option<WindowId>,
    cx: &mut App,
    f: impl FnOnce(&mut ImageCache, &mut App) -> R,
) -> Option<R> {
    match resolve(window, cx)? {
        Slot::Registry(i) => Some(cx.update_global::<ImageCaches, _>(|r, cx| {
            let out = f(&mut r.caches[i].1, cx);
            r.rebalance(i);
            out
        })),
        Slot::Global => Some(cx.update_global::<ImageCache, _>(f)),
    }
}

/// Runs `f` on the cache with [`ImageCache::id`] `id`, if it still exists (a
/// background load finishing into the cache that started it).
pub(crate) fn with_cache_id<R>(
    id: u64,
    cx: &mut App,
    f: impl FnOnce(&mut ImageCache, &mut App) -> R,
) -> Option<R> {
    if let Some(i) = cx
        .try_global::<ImageCaches>()
        .and_then(|r| r.index_of_id(id))
    {
        return Some(cx.update_global::<ImageCaches, _>(|r, cx| {
            let out = f(&mut r.caches[i].1, cx);
            r.rebalance(i);
            out
        }));
    }
    if cx.try_global::<ImageCache>().is_some_and(|c| c.id() == id) {
        return Some(cx.update_global::<ImageCache, _>(f));
    }
    None
}
