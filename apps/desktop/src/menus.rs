//! The application menu bar (spec 11a: the menu bar relocalises on a language
//! change). The menus are a pure function of the localizer, so tests read the
//! model; [`install`] sets it on the platform and rebuilds it on a locale switch.
//! The Window menu lists the workspaces to open in a new main window, rebuilt
//! when they change. The open windows list under it is macOS's own, by window
//! title (each main window is titled after its workspace). The menu is marked as
//! the windows menu, so its translated name does not matter.

use gpui::{App, Menu, MenuItem, OsAction, SharedString};

use crate::actions::pane;
use crate::actions::{
    About, BringAllToFront, CheckForUpdates, CloseWindow, CommandPalette, FocusNextPane, Hide,
    HideOthers, Minimize, NewWindow, OpenDocs, OpenKeyboardShortcuts, OpenSettings,
    OpenWorkspaceInNewWindow, PopOutConversation, PopOutThread, Quit, ReportIssue, ShowAll,
    ToggleMode, ToggleSidebar, Zoom,
};

/// A workspace in the Window menu's "Open Workspace in New Window" submenu,
/// in account order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMenuWorkspace {
    pub name: SharedString,
    /// A main window shows it: the entry is checked and brings that window
    /// forward.
    pub open: bool,
}

/// The product name; macOS replaces the app menu title with the bundle name.
pub const APP_NAME: &str = "Parla";
pub const DOCS_URL: &str = "https://justparla.com/docs/";
pub const KEYMAP_DOCS_URL: &str = "https://justparla.com/docs/keymap/";
pub const ISSUES_URL: &str = "https://github.com/oscarbc96/parla/issues";

/// The menus in menu-bar order. `mac` adds the items only macOS has (Hide,
/// Hide others, Show all); elsewhere GPUI shows no menu bar, so the model is
/// kept small rather than wrong.
pub fn build(l: &i18n::Localizer, mac: bool, workspaces: &[WindowMenuWorkspace]) -> Vec<Menu> {
    let title = |name: &str| crate::actions::title(l, name).unwrap_or_default();
    let item = |name: &str, action: &dyn Fn(String) -> MenuItem| action(title(name));

    let mut app = vec![
        item("app::About", &|n| MenuItem::action(n, About)),
        MenuItem::separator(),
        item("app::CheckForUpdates", &|n| {
            MenuItem::action(n, CheckForUpdates)
        }),
        MenuItem::separator(),
        MenuItem::action(t!(l, "menu-settings").into_owned(), OpenSettings),
        MenuItem::separator(),
    ];
    if mac {
        app.extend([
            item("app::Hide", &|n| MenuItem::action(n, Hide)),
            item("app::HideOthers", &|n| MenuItem::action(n, HideOthers)),
            item("app::ShowAll", &|n| MenuItem::action(n, ShowAll)),
            MenuItem::separator(),
        ]);
    }
    app.push(item("app::Quit", &|n| MenuItem::action(n, Quit)));

    use components::text_input as ti;
    let edit = vec![
        MenuItem::os_action(t!(l, "menu-undo").into_owned(), ti::Undo, OsAction::Undo),
        MenuItem::os_action(t!(l, "menu-redo").into_owned(), ti::Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action(t!(l, "menu-cut").into_owned(), ti::Cut, OsAction::Cut),
        MenuItem::os_action(t!(l, "menu-copy").into_owned(), ti::Copy, OsAction::Copy),
        MenuItem::os_action(t!(l, "menu-paste").into_owned(), ti::Paste, OsAction::Paste),
        MenuItem::separator(),
        MenuItem::os_action(
            t!(l, "menu-select-all").into_owned(),
            ti::SelectAll,
            OsAction::SelectAll,
        ),
    ];

    // Windows: pop the open conversation or thread out, and close this one
    // (board MultiWindow's File menu; macOS keeps Close in File).
    let file = vec![
        item("workspace::PopOutConversation", &|n| {
            MenuItem::action(n, PopOutConversation)
        }),
        item("workspace::PopOutThread", &|n| {
            MenuItem::action(n, PopOutThread)
        }),
        MenuItem::separator(),
        item("app::CloseWindow", &|n| MenuItem::action(n, CloseWindow)),
    ];

    let view = vec![
        item("workspace::ToggleSidebar", &|n| {
            MenuItem::action(n, ToggleSidebar)
        }),
        item("theme::ToggleMode", &|n| MenuItem::action(n, ToggleMode)),
        MenuItem::separator(),
        item("pane::SplitRight", &|n| {
            MenuItem::action(n, pane::SplitRight)
        }),
        item("pane::SplitDown", &|n| MenuItem::action(n, pane::SplitDown)),
        item("pane::Close", &|n| MenuItem::action(n, pane::Close)),
        item("pane::ResizeLeft", &|n| {
            MenuItem::action(n, pane::ResizeLeft)
        }),
        item("pane::ResizeRight", &|n| {
            MenuItem::action(n, pane::ResizeRight)
        }),
        item("pane::ResizeUp", &|n| MenuItem::action(n, pane::ResizeUp)),
        item("pane::ResizeDown", &|n| {
            MenuItem::action(n, pane::ResizeDown)
        }),
        item("pane::Equalize", &|n| MenuItem::action(n, pane::Equalize)),
        item("pane::ToggleZoom", &|n| {
            MenuItem::action(n, pane::ToggleZoom)
        }),
        item("pane::PopOut", &|n| MenuItem::action(n, pane::PopOut)),
        item("window::MoveToMainWindow", &|n| {
            MenuItem::action(n, crate::actions::window::MoveToMainWindow)
        }),
        item("workspace::FocusNextPane", &|n| {
            MenuItem::action(n, FocusNextPane)
        }),
        MenuItem::separator(),
        item("app::CommandPalette", &|n| {
            MenuItem::action(n, CommandPalette)
        }),
    ];

    // Moving around: history, the switcher and search, then the views that
    // span every workspace (board MenuBar's Go menu).
    use components::aggregate_views as agg;
    let go = vec![
        item("workspace::GoBack", &|n| {
            MenuItem::action(n, components::quick_switcher::GoBack)
        }),
        item("workspace::GoForward", &|n| {
            MenuItem::action(n, components::quick_switcher::GoForward)
        }),
        MenuItem::separator(),
        item("workspace::QuickSwitch", &|n| {
            MenuItem::action(n, components::quick_switcher::QuickSwitch)
        }),
        item("workspace::Search", &|n| {
            MenuItem::action(n, components::search_panel::Search)
        }),
        MenuItem::separator(),
        item("workspace::AllUnreads", &|n| {
            MenuItem::action(n, agg::AllUnreads)
        }),
        item("workspace::AllMentions", &|n| {
            MenuItem::action(n, agg::AllMentions)
        }),
        item("workspace::AllScheduled", &|n| {
            MenuItem::action(n, agg::AllScheduled)
        }),
        item("workspace::CatchUp", &|n| {
            MenuItem::action(n, components::catch_up::CatchUp)
        }),
        item("workspace::CatchUpAll", &|n| {
            MenuItem::action(n, components::catch_up_all::CatchUpAll)
        }),
        MenuItem::separator(),
        item("ai::Ask", &|n| MenuItem::action(n, crate::actions::Ask)),
    ];

    // Main windows: one per workspace (board MultiWindow's Window menu).
    let mut window = vec![
        item("app::Minimize", &|n| MenuItem::action(n, Minimize)),
        item("app::Zoom", &|n| MenuItem::action(n, Zoom)),
        MenuItem::separator(),
        item("workspace::NewWindow", &|n| MenuItem::action(n, NewWindow)),
    ];
    if !workspaces.is_empty() {
        let entries = workspaces
            .iter()
            .enumerate()
            .map(|(index, w)| {
                MenuItem::action(w.name.clone(), OpenWorkspaceInNewWindow { index }).checked(w.open)
            })
            .collect::<Vec<_>>();
        window.push(MenuItem::submenu(
            Menu::new(t!(l, "menu-open-workspace-in-new-window").into_owned()).items(entries),
        ));
    }
    window.extend([
        MenuItem::separator(),
        item("app::BringAllToFront", &|n| {
            MenuItem::action(n, BringAllToFront)
        }),
    ]);

    let help = vec![
        item("app::OpenDocs", &|n| MenuItem::action(n, OpenDocs)),
        item("app::OpenKeyboardShortcuts", &|n| {
            MenuItem::action(n, OpenKeyboardShortcuts)
        }),
        MenuItem::separator(),
        item("app::ReportIssue", &|n| MenuItem::action(n, ReportIssue)),
    ];

    vec![
        Menu::new(APP_NAME).items(app),
        Menu::new(t!(l, "menu-file").into_owned()).items(file),
        Menu::new(t!(l, "menu-edit").into_owned()).items(edit),
        Menu::new(t!(l, "menu-view").into_owned()).items(view),
        Menu::new(t!(l, "menu-go").into_owned()).items(go),
        Menu::new(t!(l, "menu-window").into_owned())
            .windows_menu()
            .items(window),
        Menu::new(t!(l, "menu-help").into_owned()).items(help),
    ]
}

/// The workspaces the menu bar was last built with.
#[derive(Default)]
struct BuiltWith(Vec<WindowMenuWorkspace>);

impl gpui::Global for BuiltWith {}

fn menu_workspaces(cx: &App) -> Vec<WindowMenuWorkspace> {
    let Some(h) = cx.try_global::<crate::workspaces::WorkspacesHandle>() else {
        return Vec::new();
    };
    let w = h.0.read(cx);
    w.accounts()
        .iter()
        .map(|a| WindowMenuWorkspace {
            name: w.display_name(&a.key, cx).unwrap_or_default(),
            open: w.window_showing(&a.key).is_some(),
        })
        .collect()
}

fn apply(cx: &mut App) {
    let l = i18n::gpui::localizer(cx);
    let workspaces = menu_workspaces(cx);
    cx.set_menus(build(&l, cfg!(target_os = "macos"), &workspaces));
    cx.set_global(BuiltWith(workspaces));
}

/// Sets the menu bar and rebuilds it whenever the language or the
/// workspaces (or which of them a window shows) change.
pub fn install(cx: &mut App) {
    apply(cx);
    i18n::gpui::on_relocalize(cx, apply);
    if let Some(h) = cx.try_global::<crate::workspaces::WorkspacesHandle>() {
        let w = h.0.clone();
        cx.subscribe(&w, |_, _: &crate::workspaces::WorkspacesEvent, cx| {
            let now = menu_workspaces(cx);
            if cx.try_global::<BuiltWith>().is_none_or(|b| b.0 != now) {
                apply(cx);
            }
        })
        .detach();
    }
}

/// What Close Window does to the window in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    Close,
    HideApp,
    Quit,
}

/// A secondary window (settings, about, pop-outs, sign-in) always closes. The
/// last of `main_windows` main windows hides the app while the tray icon can
/// bring it back, as its close button does, and closes otherwise; a main
/// window that is not the last just closes. Before any sign-in the icon has
/// nothing to keep running, so the last main window quits instead of hiding
/// (a first run must never leave a hidden process behind).
pub fn close_plan(
    is_main: bool,
    main_windows: usize,
    tray_hides: bool,
    signed_in: bool,
) -> CloseAction {
    if !is_main || main_windows > 1 || !tray_hides {
        CloseAction::Close
    } else if signed_in {
        CloseAction::HideApp
    } else {
        CloseAction::Quit
    }
}

/// Whether any account is signed in. With no workspaces state yet it is not
/// known, and it answers yes: only a known empty account list quits on close.
pub fn signed_in(cx: &App) -> bool {
    cx.try_global::<crate::workspaces::WorkspacesHandle>()
        .is_none_or(|h| !h.0.read(cx).accounts().is_empty())
}

/// Close Window: the focused window, by [`close_plan`].
pub fn close_window(cx: &mut App) {
    let Some(handle) = cx.active_window() else {
        return;
    };
    let is_main = handle.downcast::<crate::root_view::RootView>().is_some();
    match close_plan(
        is_main,
        main_windows(cx),
        crate::tray::Tray::hides_on_close(cx),
        signed_in(cx),
    ) {
        CloseAction::HideApp => crate::tray::Tray::hide_for_close(cx),
        CloseAction::Quit => cx.defer(|cx| cx.quit()),
        // Deferred: a menu action runs while the focused window is being
        // updated, and that window cannot be updated again until it returns.
        CloseAction::Close => cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }),
    }
}

/// Open main windows (one per workspace shown).
pub fn main_windows(cx: &App) -> usize {
    cx.try_global::<crate::workspaces::WorkspacesHandle>()
        .map_or(1, |h| h.0.read(cx).main_windows())
}

/// Runs `f` on the window in front once the action has returned (see
/// [`close_window`]).
fn active(cx: &mut App, f: impl FnOnce(&mut gpui::Window, &mut App) + 'static) {
    if let Some(handle) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| f(window, cx));
        });
    }
}

/// Handlers of the window and help actions (the others live next to the code
/// they drive).
pub fn register_actions(cx: &mut App) {
    // The platform implements these on macOS only (GPUI panics elsewhere).
    #[cfg(target_os = "macos")]
    {
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    }
    cx.on_action(|_: &Minimize, cx| active(cx, |w, _| w.minimize_window()));
    cx.on_action(|_: &Zoom, cx| active(cx, |w, _| w.zoom_window()));
    cx.on_action(|_: &CloseWindow, cx| close_window(cx));
    // Deferred like Close Window: the new window reads the one in front.
    cx.on_action(|_: &NewWindow, cx| {
        cx.defer(|cx| {
            crate::main_window::open_new(None, cx);
        })
    });
    cx.on_action(|a: &OpenWorkspaceInNewWindow, cx| {
        let index = a.index;
        cx.defer(move |cx| crate::main_window::open_index(index, cx));
    });
    cx.on_action(|_: &BringAllToFront, cx| {
        cx.defer(|cx| {
            for handle in cx.windows() {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            cx.activate(true);
        });
    });
    cx.on_action(|_: &OpenDocs, cx| cx.open_url(DOCS_URL));
    // The main window handles it itself; from another window (Settings,
    // About) the sheet opens on the main window, else the keymap docs.
    cx.on_action(|_: &OpenKeyboardShortcuts, cx| {
        let main = cx
            .windows()
            .into_iter()
            .find_map(|w| w.downcast::<crate::root_view::RootView>());
        let shown = main.is_some_and(|h| {
            h.update(cx, |v, window, cx| {
                window.activate_window();
                v.open_shortcuts_sheet(window, cx);
            })
            .is_ok()
        });
        if !shown {
            cx.open_url(KEYMAP_DOCS_URL);
        }
    });
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(ISSUES_URL));
}
