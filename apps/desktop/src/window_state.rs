//! Persisted windows: every main window (its workspace, size, position and
//! display) and the pop-outs, saved as they change and restored at launch
//! (`windows.restore`). Window bounds are restored when known.

use std::path::{Path, PathBuf};

use domain::{ConversationId, DraftKey, MessageTs};
use gpui::{AppContext as _, Bounds, Pixels};
use serde::{Deserialize, Serialize};
use settings::WorkspaceKey;

use crate::workspaces::WorkspacesHandle;

/// What a pop-out window shows. Only conversations and threads for now; more
/// targets can be added without breaking stored files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PopOutTarget {
    Conversation {
        #[serde(with = "ws_key")]
        ws: WorkspaceKey,
        #[serde(with = "conv_id")]
        id: ConversationId,
    },
    Thread {
        #[serde(with = "ws_key")]
        ws: WorkspaceKey,
        #[serde(with = "conv_id")]
        conversation: ConversationId,
        #[serde(with = "msg_ts")]
        root: MessageTs,
    },
}

impl PopOutTarget {
    pub fn workspace(&self) -> &WorkspaceKey {
        match self {
            Self::Conversation { ws, .. } | Self::Thread { ws, .. } => ws,
        }
    }

    pub fn conversation(ws: WorkspaceKey, id: ConversationId) -> Self {
        Self::Conversation { ws, id }
    }

    pub fn thread(ws: WorkspaceKey, conversation: ConversationId, root: MessageTs) -> Self {
        Self::Thread {
            ws,
            conversation,
            root,
        }
    }

    /// The draft its composer writes.
    pub(crate) fn draft_key(&self) -> DraftKey {
        let (conversation, thread) = match self {
            Self::Conversation { id, .. } => (id, None),
            Self::Thread {
                conversation, root, ..
            } => (conversation, Some(root.clone())),
        };
        DraftKey {
            conversation: conversation.clone(),
            thread,
        }
    }
}

mod ws_key {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use settings::WorkspaceKey;

    pub fn serialize<S: Serializer>(k: &WorkspaceKey, s: S) -> Result<S::Ok, S::Error> {
        k.to_string().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<WorkspaceKey, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

mod conv_id {
    use std::sync::Arc;

    use domain::ConversationId;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(id: &ConversationId, s: S) -> Result<S::Ok, S::Error> {
        id.0.as_ref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ConversationId, D::Error> {
        let text = String::deserialize(d)?;
        Ok(ConversationId(Arc::from(text)))
    }
}

mod msg_ts {
    use std::sync::Arc;

    use domain::MessageTs;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(ts: &MessageTs, s: S) -> Result<S::Ok, S::Error> {
        ts.0.as_ref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<MessageTs, D::Error> {
        let text = String::deserialize(d)?;
        Ok(MessageTs(Arc::from(text)))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub target: PopOutTarget,
    #[serde(default, with = "bounds_serde")]
    pub bounds: Option<Bounds<Pixels>>,
}

mod bounds_serde {
    use gpui::{Bounds, Pixels, point, px, size};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct B {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    }

    pub fn serialize<S: Serializer>(v: &Option<Bounds<Pixels>>, s: S) -> Result<S::Ok, S::Error> {
        let b = v.as_ref().map(|b| B {
            x: f32::from(b.origin.x),
            y: f32::from(b.origin.y),
            width: f32::from(b.size.width),
            height: f32::from(b.size.height),
        });
        b.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Bounds<Pixels>>, D::Error> {
        let b = Option::<B>::deserialize(d)?;
        Ok(b.map(|b| Bounds {
            origin: point(px(b.x), px(b.y)),
            size: size(px(b.width), px(b.height)),
        }))
    }
}

/// Reads `<path>`. A missing or corrupt file yields an empty list, never a panic.
pub fn load(path: &Path) -> Vec<SavedWindow> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Writes the list atomically (temp file then rename).
pub fn save(path: &Path, windows: &[SavedWindow]) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(windows).map_err(std::io::Error::other)?;
    settings::write_atomic(path, &bytes)
}

/// `<data_dir>/windows.json`.
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join("windows.json")
}

/// `<data_dir>/main_window.json`: the main window's last size and position.
pub fn main_path_in(data_dir: &Path) -> PathBuf {
    data_dir.join("main_window.json")
}

/// The main window as last left: its bounds, relative to the display it was
/// on (the platform places a window relative to its display), and that
/// display's stable id.
#[derive(Clone, Debug, PartialEq)]
pub struct MainWindow {
    pub bounds: Bounds<Pixels>,
    pub display: Option<String>,
}

/// A main window to reopen: the workspace it showed (`None` in a file from a
/// version that saved one window only) and where it was.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedMain {
    pub workspace: Option<WorkspaceKey>,
    pub window: MainWindow,
}

/// `main_window.json`. The top-level `bounds` and `display` are the window in
/// front, so versions that know one window only still read it; `windows`
/// lists every main window, front first.
#[derive(Serialize, Deserialize)]
struct MainFile {
    #[serde(default, with = "bounds_serde")]
    bounds: Option<Bounds<Pixels>>,
    #[serde(default)]
    display: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    windows: Vec<MainEntry>,
    /// App-wide sidebar width, shared by every main window.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_sidebar"
    )]
    sidebar: Option<SidebarFile>,
}

/// A sidebar entry that does not parse reads as none: the windows still load.
fn lenient_sidebar<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<SidebarFile>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct SidebarFile {
    /// Once the user set it; else the theme's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    width: Option<f32>,
    #[serde(default)]
    collapsed: bool,
    /// Width of the side panel on the right, once the user set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panel: Option<f32>,
}

/// The sidebar as last left: the width the user chose and whether it is closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedSidebar {
    pub width: Option<f32>,
    pub collapsed: bool,
}

impl From<SidebarFile> for SavedSidebar {
    fn from(f: SidebarFile) -> Self {
        Self {
            width: f.width,
            collapsed: f.collapsed,
        }
    }
}

impl From<SavedSidebar> for SidebarFile {
    fn from(s: SavedSidebar) -> Self {
        Self {
            width: s.width,
            collapsed: s.collapsed,
            panel: None,
        }
    }
}

fn read_main_file(path: &Path) -> Option<MainFile> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<MainFile>(&b).ok())
}

/// The sidebar saved for this run's data dir; `None` when never saved or
/// when no [`crate::removal::AppDirs`] is set (tests that do not set it never
/// read the real data dir).
pub fn saved_sidebar(cx: &gpui::App) -> Option<SavedSidebar> {
    let dirs = cx.try_global::<crate::removal::AppDirs>()?;
    load_sidebar(&main_path_in(&dirs.data))
}

/// The saved sidebar; `None` when missing, unreadable or never saved.
pub fn load_sidebar(path: &Path) -> Option<SavedSidebar> {
    read_main_file(path)?.sidebar.map(Into::into)
}

/// The saved side panel width; `None` when never set.
pub fn load_panel_width(path: &Path) -> Option<f32> {
    read_main_file(path)?.sidebar?.panel
}

/// The side panel width saved for this run's data dir, like [`saved_sidebar`].
pub fn saved_panel_width(cx: &gpui::App) -> Option<f32> {
    let dirs = cx.try_global::<crate::removal::AppDirs>()?;
    load_panel_width(&main_path_in(&dirs.data))
}

#[derive(Serialize, Deserialize)]
struct MainEntry {
    #[serde(default, with = "opt_ws_key")]
    workspace: Option<WorkspaceKey>,
    #[serde(default, with = "bounds_serde")]
    bounds: Option<Bounds<Pixels>>,
    #[serde(default)]
    display: Option<String>,
    /// A split window's panes (`split::saved`), read on their own so damage
    /// there loses nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panes: Option<serde_json::Value>,
}

mod opt_ws_key {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use settings::WorkspaceKey;

    pub fn serialize<S: Serializer>(k: &Option<WorkspaceKey>, s: S) -> Result<S::Ok, S::Error> {
        k.as_ref().map(|k| k.to_string()).serialize(s)
    }

    /// An unreadable key reads as none: the window still reopens.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<WorkspaceKey>, D::Error> {
        let text = Option::<String>::deserialize(d)?;
        Ok(text.and_then(|t| t.parse().ok()))
    }
}

/// The saved main windows, front first; empty when missing or unreadable. A
/// file from a version that saved one window gives that window, with no
/// workspace.
pub fn load_mains(path: &Path) -> Vec<SavedMain> {
    load_entries(path).into_iter().map(|(m, _)| m).collect()
}

/// [`load_mains`] with each window's saved panes.
pub(crate) fn load_entries(path: &Path) -> Vec<(SavedMain, Option<serde_json::Value>)> {
    let Some(f) = read_main_file(path) else {
        return Vec::new();
    };
    if f.windows.is_empty() {
        return f
            .bounds
            .map(|bounds| {
                let window = MainWindow {
                    bounds,
                    display: f.display,
                };
                (
                    SavedMain {
                        workspace: None,
                        window,
                    },
                    None,
                )
            })
            .into_iter()
            .collect();
    }
    f.windows
        .into_iter()
        .filter_map(|e| {
            let window = MainWindow {
                bounds: e.bounds?,
                display: e.display,
            };
            let main = SavedMain {
                workspace: e.workspace,
                window,
            };
            Some((main, e.panes))
        })
        .collect()
}

/// Writes the main windows (front first) atomically (temp file then rename).
/// The sidebar already in the file stays, and each workspace's panes.
pub fn save_mains(path: &Path, windows: &[SavedMain]) -> std::io::Result<()> {
    let mut kept = load_entries(path);
    let entries: Vec<_> = windows
        .iter()
        .map(|w| {
            let same = kept.iter_mut().find(|(m, _)| m.workspace == w.workspace);
            (w.clone(), same.and_then(|(_, panes)| panes.take()))
        })
        .collect();
    write_main_file(path, &entries, load_sidebar(path).map(Into::into))
}

fn write_main_file(
    path: &Path,
    windows: &[(SavedMain, Option<serde_json::Value>)],
    sidebar: Option<SidebarFile>,
) -> std::io::Result<()> {
    let front = windows.first().map(|(w, _)| &w.window);
    let bytes = serde_json::to_vec(&MainFile {
        bounds: front.map(|w| w.bounds),
        display: front.and_then(|w| w.display.clone()),
        windows: windows
            .iter()
            .map(|(w, panes)| MainEntry {
                workspace: w.workspace.clone(),
                bounds: Some(w.window.bounds),
                display: w.window.display.clone(),
                panes: panes.clone(),
            })
            .collect(),
        sidebar,
    })
    .map_err(std::io::Error::other)?;
    settings::write_atomic(path, &bytes)
}

/// The saved main window in front; `None` when missing or unreadable.
pub fn load_main(path: &Path) -> Option<MainWindow> {
    load_mains(path).into_iter().next().map(|m| m.window)
}

/// Writes one main window atomically (temp file then rename).
pub fn save_main(path: &Path, window: &MainWindow) -> std::io::Result<()> {
    save_mains(
        path,
        &[SavedMain {
            workspace: None,
            window: window.clone(),
        }],
    )
}

/// A display as the restore sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    /// Stable id (survives a restart); `None` when the platform has none.
    pub uuid: Option<String>,
    /// The usable area, in the display's own coordinates.
    pub visible: Bounds<Pixels>,
}

/// The display to reopen on: the one the window was saved on, else the
/// primary. `None` without any display.
pub fn restore_display<'a>(
    saved: Option<&str>,
    displays: &'a [DisplayInfo],
    primary: usize,
) -> Option<(usize, &'a DisplayInfo)> {
    let found = saved.and_then(|u| displays.iter().position(|d| d.uuid.as_deref() == Some(u)));
    let i = found.unwrap_or(primary);
    displays.get(i).map(|d| (i, d))
}

/// Least a saved window may overlap its display (each way) to count as
/// reachable: enough of the title bar to grab.
const MIN_VISIBLE: f32 = 120.0;

/// `saved` (relative to the display) moved and shrunk to sit fully inside
/// that display's usable area `visible`. `None` when too little of it would
/// show to be reachable: the caller then uses the default placement.
pub fn clamp_to_display(
    saved: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    min: gpui::Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    let overlap = saved.intersect(&visible);
    if f32::from(overlap.size.width) < MIN_VISIBLE.min(f32::from(saved.size.width))
        || f32::from(overlap.size.height) < MIN_VISIBLE.min(f32::from(saved.size.height))
    {
        return None;
    }
    let width = saved
        .size
        .width
        .min(visible.size.width)
        .max(min.width.min(visible.size.width));
    let height = saved
        .size
        .height
        .min(visible.size.height)
        .max(min.height.min(visible.size.height));
    let x = saved
        .origin
        .x
        .max(visible.origin.x)
        .min(visible.origin.x + visible.size.width - width);
    let y = saved
        .origin
        .y
        .max(visible.origin.y)
        .min(visible.origin.y + visible.size.height - height);
    Some(Bounds {
        origin: gpui::point(x, y),
        size: gpui::size(width, height),
    })
}

/// How long the window must stay still before its bounds are written: a drag
/// or resize is one write at its end, not one per frame. The timer is armed
/// only by a change, so an idle window has none.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// Every tracked main window, front first, written together to one file.
struct MainTracker {
    path: PathBuf,
    windows: Vec<Tracked>,
    /// The app is quitting: the windows it closes stay in the file.
    quitting: bool,
    /// The write waiting for the window to rest; dropping it cancels it.
    pending: Option<gpui::Task<()>>,
    /// Follows workspace switches and the front order.
    workspaces: Option<gpui::Subscription>,
    /// The app-wide sidebar, loaded with the tracker and written with the windows.
    sidebar: Option<SidebarFile>,
}

struct Tracked {
    id: gpui::WindowId,
    workspace: Option<WorkspaceKey>,
    window: Option<MainWindow>,
    /// Its panes while split.
    panes: Option<serde_json::Value>,
    /// Closed as the last main window: kept, so the next one reopens like it.
    closed: bool,
}

struct MainTrackerHandle(gpui::Entity<MainTracker>);

impl gpui::Global for MainTrackerHandle {}

impl MainTracker {
    fn new(path: PathBuf, cx: &mut gpui::Context<Self>) -> Self {
        cx.on_app_quit(|this, cx| {
            // The quit closes every window next: they all stay in the file.
            this.sync(cx);
            this.write();
            this.quitting = true;
            std::future::ready(())
        })
        .detach();
        let sidebar = read_main_file(&path).and_then(|f| f.sidebar);
        Self {
            sidebar,
            path,
            windows: Vec::new(),
            quitting: false,
            pending: None,
            workspaces: None,
        }
    }

    /// Takes the workspace each window shows and the front order from the
    /// workspace manager. True when either changed.
    fn sync(&mut self, cx: &gpui::App) -> bool {
        let Some(h) = cx.try_global::<WorkspacesHandle>() else {
            return false;
        };
        let mut changed = false;
        let mut next = 0;
        for (id, ws) in h.0.read(cx).main_window_order() {
            let Some(i) = self.windows.iter().position(|t| t.id == id) else {
                continue;
            };
            if self.windows[i].workspace.as_ref() != ws {
                self.windows[i].workspace = ws.cloned();
                changed = true;
            }
            if i != next {
                let t = self.windows.remove(i);
                self.windows.insert(next, t);
                changed = true;
            }
            next += 1;
        }
        changed
    }

    fn watch_workspaces(&mut self, cx: &mut gpui::Context<Self>) {
        if self.workspaces.is_some() {
            return;
        }
        let Some(w) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) else {
            return;
        };
        self.workspaces = Some(cx.observe(&w, |this, _, cx| {
            if this.sync(cx) {
                this.save_later(cx);
            }
        }));
    }

    fn add(&mut self, id: gpui::WindowId, now: Option<MainWindow>, cx: &mut gpui::Context<Self>) {
        // A new main window replaces one kept after it closed.
        self.windows.retain(|t| !t.closed && t.id != id);
        self.windows.insert(
            0,
            Tracked {
                id,
                workspace: None,
                window: now,
                panes: None,
                closed: false,
            },
        );
        self.watch_workspaces(cx);
        self.sync(cx);
    }

    fn moved(&mut self, id: gpui::WindowId, now: MainWindow, cx: &mut gpui::Context<Self>) {
        if let Some(t) = self.windows.iter_mut().find(|t| t.id == id) {
            t.window = Some(now);
        }
        self.sync(cx);
        self.save_later(cx);
    }

    fn set_panes(
        &mut self,
        id: gpui::WindowId,
        panes: Option<serde_json::Value>,
        cx: &mut gpui::Context<Self>,
    ) {
        if let Some(t) = self.windows.iter_mut().find(|t| t.id == id)
            && t.panes != panes
        {
            t.panes = panes;
            self.save_later(cx);
        }
    }

    /// Main window `id` closed. Closing one of several drops it; the last one
    /// stays so the next main window reopens where it was.
    fn closed(&mut self, id: gpui::WindowId) {
        if self.quitting {
            return;
        }
        self.windows.retain(|t| !t.closed);
        if self.windows.iter().any(|t| t.id != id) {
            self.windows.retain(|t| t.id != id);
        } else if let Some(t) = self.windows.iter_mut().find(|t| t.id == id) {
            t.closed = true;
        }
        self.write();
    }

    fn save_later(&mut self, cx: &mut gpui::Context<Self>) {
        if self.quitting {
            return;
        }
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, _| this.write()).ok();
        }));
    }

    /// Sets the sidebar and writes at once. With no window to write, the
    /// windows already in the file are kept.
    fn set_sidebar(&mut self, s: SavedSidebar) {
        let panel = self.sidebar.and_then(|f| f.panel);
        self.sidebar = Some(SidebarFile { panel, ..s.into() });
        self.write_sidebar();
    }

    fn set_panel_width(&mut self, width: Option<f32>) {
        let sidebar = self.sidebar.unwrap_or(SidebarFile {
            width: None,
            collapsed: false,
            panel: None,
        });
        self.sidebar = Some(SidebarFile {
            panel: width,
            ..sidebar
        });
        self.write_sidebar();
    }

    fn write_sidebar(&mut self) {
        self.write();
        if self.windows.iter().any(|t| t.window.is_some()) {
            return;
        }
        let kept = load_entries(&self.path);
        if let Err(e) = write_main_file(&self.path, &kept, self.sidebar) {
            crate::log::error(&format!("saving the sidebar width failed: {e}"));
        }
    }

    fn write(&mut self) {
        self.pending = None;
        let list: Vec<_> = self
            .windows
            .iter()
            .filter_map(|t| {
                let main = SavedMain {
                    workspace: t.workspace.clone(),
                    window: t.window.clone()?,
                };
                Some((main, t.panes.clone()))
            })
            .collect();
        if list.is_empty() {
            return;
        }
        if let Err(e) = write_main_file(&self.path, &list, self.sidebar) {
            crate::log::error(&format!("saving the window position failed: {e}"));
        }
    }
}

/// The window's windowed bounds and display; `None` while maximised or full
/// screen (the last windowed bounds are kept).
fn windowed(window: &gpui::Window, cx: &gpui::App) -> Option<MainWindow> {
    let gpui::WindowBounds::Windowed(bounds) = window.window_bounds() else {
        return None;
    };
    let display = window
        .display(cx)
        .and_then(|d| d.uuid().ok())
        .map(|u| u.to_string());
    Some(MainWindow { bounds, display })
}

/// Saves every main window tracked this way (its bounds, display and the
/// workspace it shows, front first) to `path` once a window has stopped
/// moving or resizing, at once when one closes, and when the app quits. It
/// lasts as long as the view `cx` belongs to.
pub fn track_main<T: 'static>(path: PathBuf, window: &mut gpui::Window, cx: &mut gpui::Context<T>) {
    let tracker = match cx.try_global::<MainTrackerHandle>() {
        Some(h) => h.0.clone(),
        None => {
            let t = cx.new(|cx| MainTracker::new(path, cx));
            cx.set_global(MainTrackerHandle(t.clone()));
            t
        }
    };
    let id = window.window_handle().window_id();
    let now = windowed(window, cx);
    tracker.update(cx, |t, cx| t.add(id, now, cx));
    {
        let tracker = tracker.clone();
        cx.on_release(move |_, cx| tracker.update(cx, |t, _| t.closed(id)))
            .detach();
    }
    cx.observe_window_bounds(window, move |_, window, cx| {
        // Maximised or full screen: keep the last windowed bounds.
        let Some(now) = windowed(window, cx) else {
            return;
        };
        tracker.update(cx, |t, cx| t.moved(id, now, cx));
    })
    .detach();
}

/// The panes of main window `id` changed; written with its bounds.
pub(crate) fn set_panes(id: gpui::WindowId, panes: Option<serde_json::Value>, cx: &mut gpui::App) {
    let Some(tracker) = cx.try_global::<MainTrackerHandle>().map(|h| h.0.clone()) else {
        return;
    };
    tracker.update(cx, |t, cx| t.set_panes(id, panes, cx));
}

/// Saves the app-wide sidebar width and state at once. Call it once when a
/// drag ends or the sidebar is toggled, never per frame. Does nothing before
/// a main window is tracked.
pub fn set_sidebar(s: SavedSidebar, cx: &mut gpui::App) {
    let Some(tracker) = cx.try_global::<MainTrackerHandle>().map(|h| h.0.clone()) else {
        return;
    };
    tracker.update(cx, |t, _| t.set_sidebar(s));
}

/// Saves the app-wide side panel width at once; like [`set_sidebar`].
pub fn set_panel_width(width: Option<f32>, cx: &mut gpui::App) {
    let Some(tracker) = cx.try_global::<MainTrackerHandle>().map(|h| h.0.clone()) else {
        return;
    };
    tracker.update(cx, |t, _| t.set_panel_width(width));
}
