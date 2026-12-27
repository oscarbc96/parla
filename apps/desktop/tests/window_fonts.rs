//! Every window draws its text in the chosen UI font, and a font that is not
//! installed falls back to the bundled face of the same kind.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use components::sign_in::SignInScreen;
use components::{AuditLogView, RegionOverlay};
use gpui::{AppContext as _, TestAppContext};
use mcp::backend::WorkspaceInfo;
use mcp::confirm::{Confirmer as _, WriteAction, WriteRequest};
use mcp::limits::ClientId;
use parla::mcp_backend::Hop;
use parla::write_confirm_window::WindowConfirmer;
use settings::{ConfigPaths, WorkspaceKey};
use store::MemoryAppStore;

use crate::support::fonts::{CHOSEN, Fonts, app, draw};

/// The `settings.json` member that picks [`CHOSEN`].
pub(crate) const CHOSEN_UI: &str = r#""ui_font_family": "Parla Test Sans""#;

/// Starts the app with the `settings.json` members `members`.
pub(crate) fn init(cx: &mut TestAppContext, members: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, format!("{{ {members} }}")).unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, paths));
    cx.executor().allow_parking();
    dir
}

/// Starts the app with `members`, runs `open` and draws what it opened.
fn drawn(members: &str, open: impl FnOnce(&mut TestAppContext)) -> Arc<Fonts> {
    let (mut cx, fonts) = app();
    let _dir = init(&mut cx, members);
    fonts.forget();
    open(&mut cx);
    draw(&mut cx);
    fonts
}

fn open_about(cx: &mut TestAppContext) {
    cx.update(|cx| parla::about::open(cx, vec![components::catalog(), parla::catalog()]));
}

fn open_confirm(cx: &mut TestAppContext) {
    let request = WriteRequest {
        client: mcp::audit::ClientInfo {
            id: ClientId(1),
            name: Arc::from("claude-code"),
            key_name: Arc::from("claude-code"),
            peer_pid: Some(7),
        },
        workspace: WorkspaceInfo {
            key: WorkspaceKey::new("fake", "W1"),
            name: Arc::from("Acme"),
            provider_display: Arc::from("Fakechat"),
            self_user: None,
            caps: domain::Capabilities::default(),
            signed_out: false,
        },
        as_user: None,
        in_app: false,
        action: WriteAction::Send {
            conversation_name: Arc::from("general"),
            thread: None,
            broadcast: false,
            text: Arc::from("hi"),
        },
    };
    let confirmer = cx.update(|cx| WindowConfirmer::new(Hop::start(cx)));
    // Left unanswered: the prompt stays open while it is drawn.
    std::mem::forget(confirmer.confirm(request));
}

#[test]
fn about_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, open_about).assert_chosen();
}

#[test]
fn ask_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, |cx| cx.update(parla::ask::open)).assert_chosen();
}

#[test]
fn the_write_prompt_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, open_confirm).assert_chosen();
}

#[test]
fn the_audit_log_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, |cx| {
        cx.update(|cx| parla::mcp_status::open_audit_log(cx, |_, _| {}));
    })
    .assert_chosen();
}

#[test]
fn the_region_overlay_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, |cx| {
        cx.add_window(|_, cx| RegionOverlay::new((1280, 720), None, cx));
    })
    .assert_chosen();
}

#[test]
fn the_sign_in_window_draws_text_in_the_chosen_ui_font() {
    drawn(CHOSEN_UI, |cx| {
        let signin = Rc::new(crate::sign_in::FakeSignIn {
            key: WorkspaceKey::new("fake", "w1"),
            signed_in: Arc::new(AtomicBool::new(false)),
            expired: Arc::new(AtomicBool::new(false)),
            runs: Rc::default(),
            outs: Rc::new(RefCell::new(Vec::new())),
        });
        cx.update(|cx| {
            parla::sign_in_window::open(
                cx,
                false,
                move |_, cx| (cx.new(|cx| SignInScreen::new(signin, cx)), None),
                |_, _| {},
            )
        });
    })
    .assert_chosen();
}

/// The audit view on its own, as a host embeds it.
#[test]
fn an_audit_view_sets_its_own_font() {
    drawn(CHOSEN_UI, |cx| {
        struct Names;
        impl components::AuditNames for Names {
            fn workspaces(&self, _: &gpui::App) -> Vec<(WorkspaceKey, gpui::SharedString)> {
                Vec::new()
            }
            fn tools(&self) -> Vec<gpui::SharedString> {
                Vec::new()
            }
            fn conversation(
                &self,
                _: &WorkspaceKey,
                _: &str,
                _: &gpui::App,
            ) -> Option<gpui::SharedString> {
                None
            }
        }
        let store = Arc::new(MemoryAppStore::default());
        cx.add_window(move |_, cx| AuditLogView::new(store, Rc::new(Names), cx));
    })
    .assert_chosen();
}

fn assert_bundled(fonts: &Fonts, family: &str) {
    let drawn = fonts.drawn();
    assert!(drawn.contains(family), "{drawn:?}");
    // Where GPUI's own fallback stack would have gone.
    assert!(!drawn.contains("Helvetica"), "{drawn:?}");
}

/// The write prompt draws its values in the code font.
#[test]
fn a_code_font_that_is_not_installed_draws_code_in_the_bundled_one() {
    let fonts = drawn(r#""buffer_font_family": "No Such Mono""#, open_confirm);
    assert_bundled(&fonts, themes::DEFAULT_MONO_FAMILY);
}

#[test]
fn a_ui_font_that_is_not_installed_falls_back_to_the_bundled_one() {
    let fonts = drawn(r#""ui_font_family": "No Such Sans""#, open_about);
    assert_bundled(&fonts, themes::DEFAULT_UI_FAMILY);
}

#[test]
fn a_theme_font_that_is_not_installed_falls_back_to_the_bundled_one() {
    let fonts = drawn("", |cx| {
        cx.update(|cx| {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("t.json"),
                r#"{ "name": "F", "themes": [
                    { "name": "Missing", "appearance": "light", "style": {
                        "font.family.ui": "No Such Sans",
                        "font.family.mono": "No Such Mono" } } ] }"#,
            )
            .unwrap();
            let errors = themes::load_user_themes(&themes::ThemeRegistry::global(cx), dir.path());
            assert!(errors.is_empty(), "{errors:?}");
            let mut s = settings::Settings::default();
            s.theme.mode = settings::ThemeMode::Light;
            s.theme.light = "Missing".into();
            themes::apply(cx, &s);
            assert_eq!(themes::fonts(cx).ui, themes::DEFAULT_UI_FAMILY);
            assert_eq!(themes::fonts(cx).mono, themes::DEFAULT_MONO_FAMILY);
        });
        open_confirm(cx);
    });
    assert_bundled(&fonts, themes::DEFAULT_MONO_FAMILY);
    assert!(fonts.drawn().contains(themes::DEFAULT_UI_FAMILY));
}

#[test]
fn installed_fonts_are_drawn_as_chosen() {
    let fonts = drawn(r#""buffer_font_family": "Parla Test Sans""#, open_confirm);
    assert!(fonts.drawn().contains(CHOSEN), "{:?}", fonts.drawn());
}
