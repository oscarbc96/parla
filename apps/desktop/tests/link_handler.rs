//! "Open conversation links in Parla": the setting drives the OS URL-scheme
//! handler through a seam, and turning it off gives the scheme back.

use std::rc::Rc;

use gpui::TestAppContext;
use parla::link_handler::{FakeSchemeHandlers, LinkHandlerStatus, LinkHandlers, Unavailable};
use parla::{handle_change, init_without_watcher};
use settings::{ChangedFile, ConfigPaths};

const OWN: &str = "com.justparla.parla";
const OTHER: &str = "com.example.chat";
const SCHEME: &str = "fakechat";

struct Env {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    state: std::path::PathBuf,
}

fn setup(cx: &mut TestAppContext, text: &str, os: Rc<FakeSchemeHandlers>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, text).unwrap();
    let state = dir.path().join("link-handlers.json");
    let p = paths.clone();
    cx.update(|cx| init_without_watcher(cx, p));
    install(cx, &state, os);
    Env {
        _dir: dir,
        paths,
        state,
    }
}

fn install(cx: &mut TestAppContext, state: &std::path::Path, os: Rc<FakeSchemeHandlers>) {
    let state = state.to_path_buf();
    cx.update(|cx| LinkHandlers::install(cx, os, OWN.into(), vec![SCHEME.into()], state));
}

fn rewrite(cx: &mut TestAppContext, env: &Env, text: &str) {
    std::fs::write(&env.paths.settings, text).unwrap();
    cx.update(|cx| handle_change(cx, ChangedFile::Settings));
    cx.run_until_parked();
}

#[gpui::test]
async fn off_by_default_never_touches_the_os(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let env = setup(cx, "{}", os.clone());
    rewrite(cx, &env, r#"{ "density": "cozy" }"#);
    assert!(os.sets().is_empty(), "{:?}", os.sets());
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OTHER));
}

#[gpui::test]
async fn turning_on_claims_the_scheme_and_off_restores_the_previous_app(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let env = setup(cx, r#"{ "links": { "open_in_parla": false } }"#, os.clone());

    rewrite(cx, &env, r#"{ "links": { "open_in_parla": true } }"#);
    assert_eq!(os.sets(), vec![(SCHEME.to_string(), OWN.to_string())]);
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OWN));

    // An unrelated change writes nothing more.
    rewrite(
        cx,
        &env,
        r#"{ "links": { "open_in_parla": true }, "density": "cozy" }"#,
    );
    assert_eq!(os.sets().len(), 1);

    rewrite(cx, &env, r#"{ "links": { "open_in_parla": false } }"#);
    assert_eq!(
        os.sets(),
        vec![
            (SCHEME.to_string(), OWN.to_string()),
            (SCHEME.to_string(), OTHER.to_string()),
        ]
    );
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OTHER));
}

/// The previous app is kept on disk, so turning the switch off in a later
/// run still gives the scheme back to it.
#[gpui::test]
async fn previous_handler_survives_a_restart(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let env = setup(cx, r#"{ "links": { "open_in_parla": true } }"#, os.clone());
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OWN));

    // A new run: the OS still points at Parla.
    let os2 = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OWN)));
    install(cx, &env.state, os2.clone());
    assert!(os2.sets().is_empty(), "already the handler");
    rewrite(cx, &env, r#"{ "links": { "open_in_parla": false } }"#);
    assert_eq!(os2.sets(), vec![(SCHEME.to_string(), OTHER.to_string())]);
}

/// Another app took the scheme while the switch was on: turning it off
/// leaves that app alone.
#[gpui::test]
async fn off_leaves_a_scheme_another_app_took(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let env = setup(cx, r#"{ "links": { "open_in_parla": true } }"#, os.clone());
    os.set_from_outside(SCHEME, Some("com.example.third"));
    rewrite(cx, &env, r#"{ "links": { "open_in_parla": false } }"#);
    assert_eq!(os.sets(), vec![(SCHEME.to_string(), OWN.to_string())]);
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some("com.example.third"));
}

/// A link Parla cannot open goes to the app that had the scheme before.
#[gpui::test]
async fn unresolved_links_go_to_the_previous_app(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let _env = setup(cx, r#"{ "links": { "open_in_parla": true } }"#, os.clone());
    let url = format!("{SCHEME}://file?team=T1&id=F1");
    assert!(cx.update(|cx| LinkHandlers::forward_unhandled(&url, cx)));
    assert_eq!(os.opened(), vec![(url, OTHER.to_string())]);
    // Other schemes are not Parla's to forward.
    assert!(!cx.update(|cx| LinkHandlers::forward_unhandled("mailto:a@example.test", cx)));
}

#[gpui::test]
async fn failures_are_logged_not_fatal(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let env = setup(cx, "{}", os.clone());
    os.fail_next_set();
    rewrite(cx, &env, r#"{ "links": { "open_in_parla": true } }"#);
    assert!(os.sets().is_empty());
    // The next change tries again.
    rewrite(
        cx,
        &env,
        r#"{ "links": { "open_in_parla": true }, "density": "cozy" }"#,
    );
    assert_eq!(os.sets(), vec![(SCHEME.to_string(), OWN.to_string())]);
}

#[gpui::test]
async fn unavailable_never_touches_the_os(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OTHER)));
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, r#"{ "links": { "open_in_parla": true } }"#).unwrap();
    let p = paths.clone();
    cx.update(|cx| init_without_watcher(cx, p));
    let state = dir.path().join("link-handlers.json");
    let installed = os.clone();
    cx.update(|cx| {
        LinkHandlers::install_unavailable(cx, installed, Unavailable::NotBundled, state)
    });
    assert!(os.sets().is_empty());
    assert_eq!(
        cx.update(|cx| LinkHandlers::status(cx)),
        LinkHandlerStatus::Unavailable(Unavailable::NotBundled)
    );
}

/// Without an installed handler (tests, the visual harness) the status is the
/// platform's: available on macOS, unavailable on Linux and Windows.
#[gpui::test]
async fn status_without_install_follows_the_platform(cx: &mut TestAppContext) {
    let status = cx.update(|cx| LinkHandlers::status(cx));
    if cfg!(target_os = "macos") {
        assert_eq!(status, LinkHandlerStatus::Available);
    } else if cfg!(target_os = "linux") {
        assert_eq!(status, LinkHandlerStatus::Unavailable(Unavailable::Linux));
    } else {
        assert_eq!(status, LinkHandlerStatus::Unavailable(Unavailable::Windows));
    }
}

#[gpui::test]
async fn broken_settings_leave_the_os_handler_alone(cx: &mut TestAppContext) {
    let os = Rc::new(FakeSchemeHandlers::with(SCHEME, Some(OWN)));
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("link-handlers.json");
    std::fs::write(&state, format!(r#"{{ "{SCHEME}": "{OTHER}" }}"#)).unwrap();
    let paths = ConfigPaths::at(dir.path());
    std::fs::write(&paths.settings, r#"{ "links": { "open_in_parla": true,,"#).unwrap();
    let p = paths.clone();
    cx.update(|cx| init_without_watcher(cx, p));
    install(cx, &state, os.clone());
    assert!(os.sets().is_empty(), "{:?}", os.sets());
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OWN));

    // Fixing the file applies the setting again: off gives the scheme back.
    std::fs::write(
        &paths.settings,
        r#"{ "links": { "open_in_parla": false } }"#,
    )
    .unwrap();
    cx.update(|cx| handle_change(cx, ChangedFile::Settings));
    cx.run_until_parked();
    assert_eq!(os.handler_of(SCHEME).as_deref(), Some(OTHER));
}
