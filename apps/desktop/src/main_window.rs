//! Main windows beyond the first (board MultiWindow): `workspace::NewWindow`
//! and "Open Workspace in New Window". Each main window shows one workspace
//! and switches on its own; a new one cascades from the window in front. With
//! `windows.restore` every main window is saved (`window_state`) and the next
//! launch reopens them all.

use std::{cell::RefCell, rc::Rc};

use gpui::{App, AppContext as _, Bounds, Pixels, WindowHandle, point, size};
use settings::WorkspaceKey;
use themes::metrics as m;

use crate::root_view::RootView;
use crate::workspaces::WorkspacesHandle;

/// Workspaces whose main window is still opening (a window opens one turn
/// after the request): a second request for the same one does not open
/// another.
#[derive(Default)]
struct OpeningMains(Vec<Option<WorkspaceKey>>);

impl gpui::Global for OpeningMains {}

/// Whether a main window on `workspace` is already on its way.
fn is_opening(workspace: &Option<WorkspaceKey>, cx: &App) -> bool {
    cx.try_global::<OpeningMains>()
        .is_some_and(|o| o.0.contains(workspace))
}

/// How far a new main window sits from the one in front, down and right.
const CASCADE: Pixels = m::SPACE_9;

/// Opens a main window on `workspace`; `None` (New Window) picks the first
/// workspace no window shows, else the active one. A workspace another main
/// window shows already brings that window forward instead.
pub fn open_new(workspace: Option<WorkspaceKey>, cx: &mut App) {
    open_new_then(workspace, cx, |_, _| {});
}

/// [`open_new`]; `then` gets the window when a new one opened.
pub(crate) fn open_new_then(
    workspace: Option<WorkspaceKey>,
    cx: &mut App,
    then: impl FnOnce(Option<WindowHandle<RootView>>, &mut App) + 'static,
) {
    let Some(w) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) else {
        return;
    };
    let (ws, open) = {
        let r = w.read(cx);
        let ws = workspace
            .clone()
            .or_else(|| r.next_unshown())
            .or_else(|| r.active().cloned());
        let open = workspace.as_ref().and_then(|k| r.window_showing(k));
        (ws, open)
    };
    if let Some(h) = open {
        let _ = h.update(cx, |_, window, _| window.activate_window());
        cx.activate(true);
        return;
    }
    if is_opening(&ws, cx) {
        return;
    }
    let bounds = cascade(cx);
    open_main(bounds, None, ws, None, cx, |opened, cx| {
        cx.activate(true);
        then(opened, cx);
    });
}

/// The window in front's bounds moved down and right, else the default size
/// centred.
fn cascade(cx: &mut App) -> Bounds<Pixels> {
    let front = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).front_window());
    let from = front.and_then(|h| h.update(cx, |_, window, _| window.bounds()).ok());
    match from {
        Some(b) => Bounds {
            origin: point(b.origin.x + CASCADE, b.origin.y + CASCADE),
            size: b.size,
        },
        None => Bounds::centered(
            None,
            size(m::LAYOUT_WINDOW_WIDTH, m::LAYOUT_WINDOW_HEIGHT),
            cx,
        ),
    }
}

/// The `index`th workspace (account order), for the Window menu's submenu.
pub fn open_index(index: usize, cx: &mut App) {
    let key = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).accounts().get(index).map(|a| a.key.clone()));
    if let Some(k) = key {
        open_new(Some(k), cx);
    }
}

/// The data dir of this run (tests set [`crate::removal::AppDirs`]).
fn state_path(cx: &App) -> std::path::PathBuf {
    let data = cx
        .try_global::<crate::removal::AppDirs>()
        .map(|d| d.data.clone())
        .unwrap_or_else(settings::paths::data_dir);
    crate::window_state::main_path_in(&data)
}

/// `windows.restore`: main windows are saved and reopen as left.
fn restores(cx: &App) -> bool {
    cx.try_global::<settings::SettingsStore>()
        .is_none_or(|s| s.current().windows.restore)
}

/// Opens a main window on `workspace` (the active one when `None`) at
/// `bounds` on `display`; saved for the next launch with `windows.restore`.
/// `then` gets the window once it exists (`None`: it could not open). `false`
/// (and `then` never runs) when there are no workspaces to show.
fn open_main(
    bounds: Bounds<Pixels>,
    display: Option<gpui::DisplayId>,
    workspace: Option<WorkspaceKey>,
    panes: Option<serde_json::Value>,
    cx: &mut App,
    then: impl FnOnce(Option<WindowHandle<RootView>>, &mut App) + 'static,
) -> bool {
    let Some(w) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) else {
        return false;
    };
    let registry = w.read(cx).registry().clone();
    let track = restores(cx).then(|| state_path(cx));
    cx.default_global::<OpeningMains>()
        .0
        .push(workspace.clone());
    let opening_key = workspace.clone();
    components::open_window::open_then(
        cx,
        crate::window_options::main_on(bounds, display),
        move |window, cx| {
            cx.new(|cx| {
                let mut view = RootView::with_workspaces_on(&registry, w, workspace, window, cx);
                if let Some(path) = track {
                    crate::window_state::track_main(path, window, cx);
                }
                if let Some(panes) = panes {
                    view.restore_panes(&panes, window, cx);
                }
                view
            })
        },
        move |opened, cx| {
            let o = cx.default_global::<OpeningMains>();
            if let Some(i) = o.0.iter().position(|k| *k == opening_key) {
                o.0.remove(i);
            }
            if opened.is_none() {
                crate::log::error("failed to open window");
            }
            then(opened, cx);
        },
    );
    true
}

/// The saved main windows to reopen, front first: those of removed
/// workspaces and a second one on the same workspace (one main window per
/// workspace) are left out, and a window from a file that saved one window
/// (no workspace) only reopens in front.
fn reopenable(
    mut saved: Vec<crate::window_state::SavedMain>,
    cx: &App,
) -> Vec<crate::window_state::SavedMain> {
    let Some(h) = cx.try_global::<WorkspacesHandle>() else {
        return Vec::new();
    };
    let accounts = h.0.read(cx).accounts();
    let mut seen: Vec<WorkspaceKey> = Vec::new();
    let mut first = true;
    saved.retain(|s| {
        let keep = match &s.workspace {
            None => first,
            Some(k) if accounts.iter().any(|a| &a.key == k) && !seen.contains(k) => {
                seen.push(k.clone());
                true
            }
            Some(_) => false,
        };
        first &= !keep;
        keep
    });
    saved
}

/// One window to open: its place, workspace and saved panes.
type Planned = (
    Bounds<Pixels>,
    Option<gpui::DisplayId>,
    Option<WorkspaceKey>,
    Option<serde_json::Value>,
);

/// Opens the main windows as last left: with `windows.restore` on, every
/// saved one (only the one in front when `all` is false) on its workspace,
/// size, position and display, back to front so the front one ends in front;
/// otherwise, or with none saved, one window at the default size, centred.
/// `then` gets the window in front once every window exists (`None` when none
/// opened).
pub fn open_saved(
    all: bool,
    cx: &mut App,
    then: impl FnOnce(Option<WindowHandle<RootView>>, &mut App) + 'static,
) {
    use crate::window_state as ws;
    let entries = if restores(cx) {
        ws::load_entries(&state_path(cx))
    } else {
        Vec::new()
    };
    let mut saved = reopenable(entries.iter().map(|(m, _)| m.clone()).collect(), cx);
    if !all {
        saved.truncate(1);
    }
    let min = size(m::LAYOUT_WINDOW_MIN_WIDTH, m::LAYOUT_WINDOW_MIN_HEIGHT);
    // Bounds are relative to a display: reopen on the one the window was
    // saved on (else the primary) and clamp to it only.
    let platform_displays = cx.displays();
    let displays: Vec<ws::DisplayInfo> = platform_displays
        .iter()
        .map(|d| ws::DisplayInfo {
            uuid: d.uuid().ok().map(|u| u.to_string()),
            visible: d.visible_bounds(),
        })
        .collect();
    let primary = cx
        .primary_display()
        .and_then(|p| platform_displays.iter().position(|d| d.id() == p.id()))
        .unwrap_or(0);
    let default = Bounds::centered(
        None,
        size(m::LAYOUT_WINDOW_WIDTH, m::LAYOUT_WINDOW_HEIGHT),
        cx,
    );
    let plan: Vec<Planned> = if saved.is_empty() {
        vec![(default, None, None, None)]
    } else {
        saved
            .into_iter()
            .rev()
            .map(|s| {
                let panes = entries
                    .iter()
                    .find(|(m, _)| *m == s)
                    .and_then(|(_, p)| p.clone());
                let placed = ws::restore_display(s.window.display.as_deref(), &displays, primary)
                    .and_then(|(i, d)| {
                        let b = ws::clamp_to_display(s.window.bounds, d.visible, min)?;
                        Some((b, platform_displays[i].id()))
                    });
                match placed {
                    Some((b, id)) => (b, Some(id), s.workspace, panes),
                    None => (default, None, s.workspace, panes),
                }
            })
            .collect()
    };
    // Back to front: the last window that opens is the one in front.
    let state = Rc::new(RefCell::new((plan.len(), None, Some(then))));
    for (bounds, display, workspace, panes) in plan {
        let slot = state.clone();
        let started = open_main(bounds, display, workspace, panes, cx, move |opened, cx| {
            let mut st = slot.borrow_mut();
            st.0 -= 1;
            if opened.is_some() {
                st.1 = opened;
            }
            if st.0 > 0 {
                return;
            }
            let (front, then) = (st.1, st.2.take());
            drop(st);
            cx.activate(true);
            if let Some(then) = then {
                then(front, cx);
            }
        });
        if !started {
            // No workspaces to show: nothing opens.
            if let Some(then) = state.borrow_mut().2.take() {
                then(None, cx);
            }
            return;
        }
    }
}
