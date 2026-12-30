//! The macOS menu bar: structure, action wiring, translations and where Close
//! Window goes.

use gpui::{
    Context, IntoElement, OsAction, OwnedMenu, OwnedMenuItem, Render, TestAppContext, Window, div,
};
use i18n::{LocalePref, LocaleSet, Localizer};
use parla::actions::CloseWindow;
use parla::menus::{CloseAction, WindowMenuWorkspace, build, close_plan};

fn localizer(code: &str) -> Localizer {
    let chain = i18n::chain(
        &LocalePref::Code(code.parse().unwrap()),
        &[],
        LocaleSet::embedded(),
    );
    Localizer::new(chain, &[components::catalog(), parla::catalog()]).unwrap()
}

fn menus(code: &str, mac: bool) -> Vec<OwnedMenu> {
    menus_with(code, mac, &[])
}

fn menus_with(code: &str, mac: bool, workspaces: &[WindowMenuWorkspace]) -> Vec<OwnedMenu> {
    build(&localizer(code), mac, workspaces)
        .into_iter()
        .map(|m| m.owned())
        .collect()
}

/// `(label, action name, os action)` of every action item, separators skipped.
fn os_name(os: Option<OsAction>) -> Option<&'static str> {
    os.map(|o| match o {
        OsAction::Cut => "cut",
        OsAction::Copy => "copy",
        OsAction::Paste => "paste",
        OsAction::SelectAll => "select-all",
        OsAction::Undo => "undo",
        OsAction::Redo => "redo",
    })
}

fn actions(menu: &OwnedMenu) -> Vec<(String, String, Option<&'static str>)> {
    menu.items
        .iter()
        .filter_map(|i| match i {
            OwnedMenuItem::Action {
                name,
                action,
                os_action,
                ..
            } => Some((name.clone(), action.name().to_string(), os_name(*os_action))),
            _ => None,
        })
        .collect()
}

fn names(menu: &OwnedMenu) -> Vec<String> {
    actions(menu).into_iter().map(|a| a.1).collect()
}

fn menu<'a>(all: &'a [OwnedMenu], name: &str) -> &'a OwnedMenu {
    all.iter().find(|m| m.name == name).unwrap_or_else(|| {
        panic!(
            "no {name} menu in {:?}",
            all.iter().map(|m| &m.name).collect::<Vec<_>>()
        )
    })
}

#[test]
fn top_level_menus_in_order() {
    let all = menus("en", true);
    let titles: Vec<_> = all.iter().map(|m| m.name.to_string()).collect();
    assert_eq!(
        titles,
        ["Parla", "File", "Edit", "View", "Go", "Window", "Help"]
    );
}

/// File (board MultiWindow): pop the open conversation or thread out into its
/// own window, and close the window; Window keeps the arrangement items.
#[test]
fn file_menu_pops_out_and_closes() {
    let all = menus("en", true);
    assert_eq!(
        names(menu(&all, "File")),
        [
            "workspace::PopOutConversation",
            "workspace::PopOutThread",
            "app::CloseWindow",
        ]
    );
}

#[test]
fn app_menu_wiring() {
    let all = menus("en", true);
    assert_eq!(
        names(menu(&all, "Parla")),
        [
            "app::About",
            "app::CheckForUpdates",
            "app::OpenSettings",
            "app::Hide",
            "app::HideOthers",
            "app::ShowAll",
            "app::Quit",
        ]
    );
    let labels: Vec<_> = actions(menu(&all, "Parla"))
        .into_iter()
        .map(|a| a.0)
        .collect();
    assert_eq!(labels[2], "Settings\u{2026}");
    assert_eq!(labels[3], "Hide Parla");
}

#[test]
fn edit_menu_uses_os_actions() {
    let all = menus("en", true);
    let got = actions(menu(&all, "Edit"));
    let want = [
        ("text_input::Undo", "undo"),
        ("text_input::Redo", "redo"),
        ("text_input::Cut", "cut"),
        ("text_input::Copy", "copy"),
        ("text_input::Paste", "paste"),
        ("text_input::SelectAll", "select-all"),
    ];
    assert_eq!(got.len(), want.len());
    for ((_, name, os), (want_name, want_os)) in got.iter().zip(want) {
        assert_eq!(name, want_name);
        assert_eq!(*os, Some(want_os));
    }
}

#[test]
fn view_window_and_help_wiring() {
    let all = menus("en", true);
    assert_eq!(
        names(menu(&all, "View")),
        [
            "workspace::ToggleSidebar",
            "theme::ToggleMode",
            "pane::SplitRight",
            "pane::SplitDown",
            "pane::Close",
            "pane::ResizeLeft",
            "pane::ResizeRight",
            "pane::ResizeUp",
            "pane::ResizeDown",
            "pane::Equalize",
            "pane::ToggleZoom",
            "pane::PopOut",
            "window::MoveToMainWindow",
            "workspace::FocusNextPane",
            "app::CommandPalette"
        ]
    );
    assert_eq!(
        names(menu(&all, "Go")),
        [
            "workspace::GoBack",
            "workspace::GoForward",
            "workspace::QuickSwitch",
            "workspace::Search",
            "workspace::AllUnreads",
            "workspace::AllMentions",
            "workspace::AllScheduled",
            "workspace::CatchUp",
            "workspace::CatchUpAll",
            "ai::Ask",
        ]
    );
    assert_eq!(
        names(menu(&all, "Window")),
        [
            "app::Minimize",
            "app::Zoom",
            "workspace::NewWindow",
            "app::BringAllToFront"
        ]
    );
    assert_eq!(
        names(menu(&all, "Help")),
        [
            "app::OpenDocs",
            "app::OpenKeyboardShortcuts",
            "app::ReportIssue"
        ]
    );
}

#[test]
fn every_action_is_registered() {
    for mac in [true, false] {
        for m in menus("en", mac) {
            for name in names(&m) {
                assert!(parla::actions::is_known(&name), "{name} is not in KNOWN");
            }
        }
    }
}

#[test]
fn other_platforms_have_no_hide_items() {
    let all = menus("en", false);
    let app = names(menu(&all, "Parla"));
    for gone in ["app::Hide", "app::HideOthers", "app::ShowAll"] {
        assert!(!app.contains(&gone.to_string()), "{app:?}");
    }
    assert!(app.contains(&"app::Quit".to_string()));
}

#[test]
fn labels_are_translated_in_every_locale() {
    let en = menus("en", true);
    for locale in ["es", "ca"] {
        let other = menus(locale, true);
        for (a, b) in en.iter().zip(&other) {
            assert!(!b.name.is_empty());
            for (x, y) in actions(a).iter().zip(actions(b).iter()) {
                assert!(
                    !y.0.is_empty() && !y.0.starts_with("menu-"),
                    "{locale}: {y:?}"
                );
                assert_eq!(x.1, y.1, "same wiring in {locale}");
            }
        }
    }
    let es = menus("es", true);
    assert_eq!(es[1].name, "Archivo");
    assert_eq!(es[2].name, "Edición");
    let labels: Vec<_> = actions(menu(&es, "Parla"))
        .into_iter()
        .map(|a| a.0)
        .collect();
    assert_eq!(labels[3], "Ocultar Parla");
}

#[test]
fn close_plan_routes_by_window_kind() {
    // A secondary window always closes; the main window hides with the icon on.
    assert_eq!(close_plan(false, 1, true, true), CloseAction::Close);
    assert_eq!(close_plan(false, 1, false, true), CloseAction::Close);
    assert_eq!(close_plan(true, 1, true, true), CloseAction::HideApp);
    assert_eq!(close_plan(true, 1, false, true), CloseAction::Close);
    // With several main windows, one that is not the last just closes.
    assert_eq!(close_plan(true, 2, true, true), CloseAction::Close);
}

#[test]
fn close_plan_quits_before_sign_in() {
    // Before any sign-in there is nothing for the icon to keep running: closing
    // the last main window quits, so a first run never leaves a hidden process
    // (PAR-177: the installer's "Run Parla" left one only Task Manager ended).
    assert_eq!(close_plan(true, 1, true, false), CloseAction::Quit);
    assert_eq!(close_plan(true, 1, false, false), CloseAction::Close);
    assert_eq!(close_plan(false, 1, true, false), CloseAction::Close);
    assert_eq!(close_plan(true, 2, true, false), CloseAction::Close);
}

struct Secondary;

impl Render for Secondary {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[gpui::test]
fn close_window_closes_the_focused_secondary_window(cx: &mut TestAppContext) {
    cx.update(parla::menus::register_actions);
    let other = cx.add_window(|_, _| Secondary);
    let (_, vcx) = cx.add_window_view(|_, _| Secondary);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    assert_eq!(vcx.update(|_, cx| cx.windows().len()), 2);
    // The menu item dispatches the action at the window in front.
    vcx.dispatch_action(CloseWindow);
    let left = vcx.cx.update(|cx| cx.windows());
    assert_eq!(left.len(), 1, "only the focused window closes");
    assert_eq!(left[0].window_id(), other.window_id());
}

#[test]
fn mac_only_actions_stay_out_of_the_palette_elsewhere() {
    for name in ["app::Hide", "app::HideOthers", "app::ShowAll"] {
        assert!(parla::actions::unsupported_here(name, false), "{name}");
        assert!(!parla::actions::unsupported_here(name, true), "{name}");
    }
    for name in ["app::Minimize", "app::Zoom", "app::Quit"] {
        assert!(!parla::actions::unsupported_here(name, false), "{name}");
    }
}

/// Window (board MultiWindow): New Window, then "Open Workspace in New
/// Window" with one entry per workspace, those open in a window checked.
#[test]
fn window_menu_opens_workspaces_in_new_windows() {
    let ws = [
        WindowMenuWorkspace {
            name: "Northwind".into(),
            open: true,
        },
        WindowMenuWorkspace {
            name: "Fieldwork".into(),
            open: false,
        },
    ];
    let all = menus_with("en", true, &ws);
    let window = menu(&all, "Window");
    let labels: Vec<_> = actions(window).into_iter().map(|a| a.0).collect();
    assert!(labels.contains(&"New window".to_string()), "{labels:?}");
    let sub = window
        .items
        .iter()
        .find_map(|i| match i {
            OwnedMenuItem::Submenu(m) => Some(m),
            _ => None,
        })
        .expect("the workspaces submenu");
    assert_eq!(sub.name, "Open workspace in new window");
    let entries: Vec<_> = sub
        .items
        .iter()
        .filter_map(|i| match i {
            OwnedMenuItem::Action { name, checked, .. } => Some((name.to_string(), *checked)),
            _ => None,
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("Northwind".to_string(), true),
            ("Fieldwork".to_string(), false)
        ]
    );
    // No workspaces: no submenu.
    let none = menus("en", true);
    assert!(
        !menu(&none, "Window")
            .items
            .iter()
            .any(|i| matches!(i, OwnedMenuItem::Submenu(_)))
    );
}

/// macOS lists the open windows in the menu marked as its windows menu, which
/// must not depend on the menu's translated name.
#[test]
fn the_window_menu_is_marked_as_such_in_every_language() {
    for (code, title) in [("en", "Window"), ("es", "Ventana"), ("ca", "Finestra")] {
        let marked: Vec<String> = menus(code, true)
            .into_iter()
            .filter(|m| m.windows_menu)
            .map(|m| m.name.to_string())
            .collect();
        assert_eq!(marked, [title], "{code}");
    }
}

#[gpui::test]
fn the_window_menu_stays_marked_after_a_language_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, settings::ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, LocalePref::Code("en".parse().unwrap()));
        parla::menus::install(cx);
    });
    for (code, title) in [("es", "Ventana"), ("ca", "Finestra"), ("en", "Window")] {
        cx.update(|cx| i18n::gpui::set_pref(cx, LocalePref::Code(code.parse().unwrap())));
        cx.run_until_parked();
        let marked: Vec<String> = cx
            .update(|cx| cx.get_menus())
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.windows_menu)
            .map(|m| m.name.to_string())
            .collect();
        assert_eq!(marked, [title], "{code}");
    }
}
