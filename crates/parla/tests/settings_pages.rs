//! The Settings window's MCP, Calls, Workspaces and privacy, and Advanced
//! pages: each control writes its key, the app reads it back, and the
//! destructive actions ask first.

use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, point, px,
};
use i18n::LocalePref;
use parla::plugins::download::{DownloadError, Downloader};
use parla::plugins::exec::ExecResolver;
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::official;
use parla::plugins::secrets::MemorySecrets;
use parla::settings_window::{
    AdvancedChange, CallsChange, GithubExecState, McpChange, McpWorkspaceField, Page, PluginChange,
    PrivacyChange, SettingChange, SettingsView, StorageChange, github_exec_lines,
    github_exec_write_lines, github_pattern_lines, mcp_client_config, step,
};
use settings::{ConfigPaths, JoinWith, SettingsStore, WorkspaceKey};
use sha2::{Digest, Sha256};
use store::{AppStore as _, MemoryAppStore};

fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, ConfigPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let p = paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
    });
    (dir, paths)
}

fn open_on<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
    page: Page,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let path = paths.settings.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, _| parla::settings_window::view_on(path, "1.2.3".into(), page));
    vcx.run_until_parked();
    (view, vcx)
}

/// Reloads the store from the file, as the file watcher does after a write.
fn reload(vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    vcx.run_until_parked();
}

/// A manager with no installed packages, so the card's state comes from disk
/// as it does in the app rather than from the mere presence of a plugin
/// setting.
fn empty_plugin_manager(cx: &mut TestAppContext, paths: &ConfigPaths) {
    let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_downloader(Arc::new(OnePackage(Vec::new())));
    let secrets = Arc::new(MemorySecrets::new());
    let manager = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    cx.update(|cx| cx.set_global(manager));
}

fn click(vcx: &mut VisualTestContext, id: &str) {
    let key = Box::leak(id.to_string().into_boxed_str());
    let mut b = vcx
        .debug_bounds(key)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    // The Plugins page is taller than the window now that it also lists the
    // renderer plugins. Scroll a control into view before clicking it.
    let win = vcx.update(|window, _| window.bounds());
    let below = b.origin.y + b.size.height + px(12.0) - win.size.height;
    if below > px(0.0) {
        vcx.simulate_event(ScrollEvent {
            position: point(win.size.width * 0.5, win.size.height * 0.5),
            delta: ScrollDelta::Pixels(point(px(0.0), -below)),
            modifiers: Modifiers::none(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        vcx.run_until_parked();
        b = vcx
            .debug_bounds(key)
            .unwrap_or_else(|| panic!("{id} is drawn after scrolling"));
    }
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.run_until_parked();
}

/// Draws the frame the confirmation was created in, then answers it. The
/// destructive confirmations are the app's own dialog, not a system prompt.
fn answer(vcx: &mut VisualTestContext, confirm: bool) {
    draw(vcx);
    click(
        vcx,
        if confirm {
            "confirm-ok"
        } else {
            "confirm-cancel"
        },
    );
    draw(vcx);
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
}

/// The settings the app reads now (the store after the watcher's reload).
fn live(vcx: &mut VisualTestContext) -> settings::Settings {
    vcx.update(|_, cx| cx.global::<SettingsStore>().current().clone())
}

#[test]
fn page_changes_name_their_key_and_json_value() {
    let c = |path: Vec<String>, raw: String| (path.join("."), raw);
    let m = McpChange::Workspace("fake/w1".into(), McpWorkspaceField::AllowWrites, true);
    assert_eq!(
        c(m.key_path(), m.raw_json()),
        ("mcp.workspaces.fake/w1.allow_writes".into(), "true".into())
    );
    let k = CallsChange::JoinWith(JoinWith::ProviderApp);
    assert_eq!(
        c(k.key_path(), k.raw_json()),
        ("calls.join_with".into(), "\"provider_app\"".into())
    );
    let k = CallsChange::Ringtone("none".into());
    assert_eq!(
        c(k.key_path(), k.raw_json()),
        ("calls.ringtone".into(), "\"none\"".into())
    );
    let k = CallsChange::InputDevice(Some("USB Mic".into()));
    assert_eq!(
        c(k.key_path(), k.raw_json()),
        ("calls.input_device".into(), "\"USB Mic\"".into())
    );
    let k = CallsChange::OutputDevice(None);
    assert_eq!(
        c(k.key_path(), k.raw_json()),
        ("calls.output_device".into(), "null".into())
    );
    let k = CallsChange::Camera(Some("USB Camera".into()));
    assert_eq!(
        c(k.key_path(), k.raw_json()),
        ("calls.camera".into(), "\"USB Camera\"".into())
    );
    let s = StorageChange::RetentionDays(30);
    assert_eq!(
        c(s.key_path(), s.raw_json()),
        ("storage.retention_days".into(), "30".into())
    );
    let l = AdvancedChange::LogLevel(settings::LogLevel::Debug);
    assert_eq!(
        c(l.key_path(), l.raw_json()),
        ("log.level".into(), "\"debug\"".into())
    );
    let a = AdvancedChange::MessageWindow(500);
    assert_eq!(
        c(a.key_path(), a.raw_json()),
        ("performance.message_window".into(), "500".into())
    );
}

#[test]
fn steppers_walk_a_ladder_and_snap_odd_values() {
    let ladder = [8, 16, 32];
    assert_eq!(step(&ladder, 8, true), 16);
    assert_eq!(step(&ladder, 32, true), 32, "stays at the top");
    assert_eq!(step(&ladder, 8, false), 8, "stays at the bottom");
    assert_eq!(step(&ladder, 20, true), 32);
    assert_eq!(step(&ladder, 20, false), 16);
}

#[test]
fn client_config_runs_the_app_binary_with_mcp() {
    let text = mcp_client_config(std::path::Path::new("/Apps/Parla.app/Contents/MacOS/parla"));
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["mcpServers"]["parla"]["command"],
        "/Apps/Parla.app/Contents/MacOS/parla"
    );
    assert_eq!(v["mcpServers"]["parla"]["args"][0], "mcp");
}

#[gpui::test]
fn mcp_controls_write_their_keys_and_apply_live(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // A workspace already in the policy shows a row even without a session.
    std::fs::write(
        &paths.settings,
        r#"{ "mcp": { "workspaces": { "fake/w1": { "enabled": false } } } }"#,
    )
    .unwrap();
    let (_view, vcx) = open_on(cx, &paths, Page::Mcp);
    reload(vcx);
    assert!(vcx.debug_bounds("settings-mcp-tool-send_message").is_some());
    // The header shows the server state beside its switch.
    assert!(
        vcx.debug_bounds("settings-mcp-off").is_some(),
        "off by default"
    );
    click(vcx, "settings-mcp-enabled");
    reload(vcx);
    assert!(
        vcx.debug_bounds("settings-mcp-running").is_some(),
        "running"
    );
    click(vcx, "settings-mcp-ws-0-enabled");
    click(vcx, "settings-mcp-ws-0-writes");
    click(vcx, "settings-mcp-ws-0-confirm");
    reload(vcx);
    let s = live(vcx);
    assert!(s.mcp.enabled);
    let ws = s.mcp.workspace(&WorkspaceKey::new("fake", "w1"));
    assert!(ws.enabled && ws.allow_writes);
    assert!(!ws.confirm_writes, "the default was on");

    click(vcx, "settings-mcp-copy-config");
    let copied = vcx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert!(copied.contains("\"mcp\""), "{copied}");
}

struct OnePackage(Vec<u8>);

impl Downloader for OnePackage {
    fn fetch<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        let bytes = self.0.clone();
        Box::pin(async move { Ok(bytes) })
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

/// A manager whose download answers with the GIPHY package built from
/// `target/plugins`; `None` (skip) without a matching package.
fn giphy_manager(paths: &ConfigPaths) -> Option<PluginManager> {
    let Some(package) = parla::plugins::official::get("giphy").and_then(|o| o.package) else {
        eprintln!("skipped: GIPHY has no package; run `mise run plugins:package`");
        return None;
    };
    let wasm = repo_root().join("target/plugins/giphy.wasm");
    if !wasm.is_file() {
        eprintln!("skipped: giphy.wasm is missing; run `mise run plugins:build`");
        return None;
    }
    let bytes = match plugin_host::package::pack_source(&repo_root().join("plugins/giphy"), &wasm) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("skipped: cannot pack giphy: {e}");
            return None;
        }
    };
    let sha: [u8; 32] = Sha256::digest(&bytes).into();
    if sha != package.sha256 {
        eprintln!("skipped: giphy's package differs; run `mise run plugins:package` and rebuild");
        return None;
    }
    let secrets = Arc::new(MemorySecrets::new());
    let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(Arc::new(store::MemoryAppStore::default()))
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_downloader(Arc::new(OnePackage(bytes)));
    let manager = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    Some(manager)
}

/// Installs GIPHY from the package built from `target/plugins` so the page
/// shows an installed provider. False (skip) without a matching package.
fn install_giphy(cx: &mut TestAppContext, paths: &ConfigPaths) -> bool {
    let Some(manager) = giphy_manager(paths) else {
        return false;
    };
    if let Err(e) = futures::executor::block_on(manager.install("giphy")) {
        eprintln!("skipped: cannot install giphy: {e:?}");
        return false;
    }
    cx.update(|cx| cx.set_global(manager));
    true
}

/// Install opens the consent dialog; Cancel leaves nothing behind, and
/// Install in the dialog installs.
#[gpui::test]
fn gif_install_asks_for_consent_first(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let Some(manager) = giphy_manager(&paths) else {
        return;
    };
    cx.update(|cx| cx.set_global(manager));
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    let installed = paths.plugins_dir.join("giphy");
    click(vcx, "settings-gif-giphy-install");
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    assert!(vcx.debug_bounds("plugin-install-dialog").is_some());
    assert!(vcx.debug_bounds("plugin-install-cap-0").is_some());
    assert!(!installed.exists(), "nothing is installed before Install");
    click(vcx, "plugin-install-cancel");
    let p = paths.plugins_dir.clone();
    support::settle_visual_until(vcx, move |_| {
        !p.exists() || std::fs::read_dir(&p).unwrap().next().is_none()
    });
    assert!(vcx.debug_bounds("plugin-install-dialog").is_none());
    assert!(!installed.exists(), "Cancel installs nothing");
    assert!(live(vcx).plugins.entry("giphy").is_none());

    click(vcx, "settings-gif-giphy-install");
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    // The focus starts on Cancel; Install is a click.
    click(vcx, "plugin-install-confirm");
    let done = installed.clone();
    support::settle_visual_until(vcx, move |_| done.join("0.1.0/plugin.wasm").is_file());
    reload(vcx);
    assert!(live(vcx).plugins.entry("giphy").is_some_and(|e| e.enabled));
}

/// Browse plugins opens the browser over the Plugins page; Install on a
/// card opens the same consent dialog, and Back returns to the page.
#[gpui::test]
fn plugin_browser_install_asks_for_consent_first(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let Some(manager) = giphy_manager(&paths) else {
        return;
    };
    cx.update(|cx| cx.set_global(manager));
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    click(vcx, "settings-plugins-browse");
    assert!(vcx.update(|_, cx| view.read(cx).plugin_browser_open()));
    assert!(vcx.debug_bounds("plugin-browser-card-giphy").is_some());
    assert!(
        vcx.debug_bounds("plugin-browser-card-github-previewer")
            .is_some()
    );

    // Updates is empty: nothing is installed yet.
    click(vcx, "plugin-browser-tab-updates");
    assert!(vcx.debug_bounds("plugin-browser-empty").is_some());
    assert!(vcx.debug_bounds("plugin-browser-card-giphy").is_none());
    click(vcx, "plugin-browser-tab-discover");

    // The search narrows the cards.
    view.update(vcx, |v, cx| v.set_plugin_search("previews", cx));
    draw(vcx);
    assert!(vcx.debug_bounds("plugin-browser-card-giphy").is_none());
    assert!(
        vcx.debug_bounds("plugin-browser-card-github-previewer")
            .is_some()
    );
    view.update(vcx, |v, cx| v.set_plugin_search("", cx));
    draw(vcx);

    let installed = paths.plugins_dir.join("giphy");
    click(vcx, "plugin-browser-giphy-install");
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    assert!(vcx.debug_bounds("plugin-install-dialog").is_some());
    assert!(!installed.exists(), "nothing is installed before Install");
    click(vcx, "plugin-install-cancel");
    assert!(vcx.debug_bounds("plugin-install-dialog").is_none());
    assert!(!installed.exists(), "Cancel installs nothing");

    click(vcx, "plugin-browser-back");
    assert!(!vcx.update(|_, cx| view.read(cx).plugin_browser_open()));
    assert!(vcx.debug_bounds("settings-gif-giphy-install").is_some());
}

/// Without gh the browser's GitHub previewer card disables Install and says
/// why, like the page's own card; with gh it is enabled.
#[gpui::test]
fn plugin_browser_disables_install_without_gh(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    if official::get("github-previewer").is_none_or(|o| o.package.is_none()) {
        eprintln!("skipped: the GitHub previewer has no package in this build");
        return;
    }
    let pin = |cx: &mut gpui::App, detected: Option<PathBuf>| {
        cx.set_global(GithubExecState {
            detected,
            user_path: String::new(),
            path_problem: None,
            installed: false,
            enabled: false,
        });
    };
    cx.update(|cx| pin(cx, None));
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    click(vcx, "settings-plugins-browse");
    assert!(vcx.update(|_, cx| view.read(cx).plugin_browser_open()));
    assert!(
        vcx.debug_bounds("plugin-browser-github-previewer-install-disabled")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("plugin-browser-github-previewer-missing")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("plugin-browser-github-previewer-install")
            .is_none()
    );

    vcx.update(|_, cx| pin(cx, Some(PathBuf::from("/usr/local/bin/gh"))));
    view.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    assert!(
        vcx.debug_bounds("plugin-browser-github-previewer-install")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("plugin-browser-github-previewer-missing")
            .is_none()
    );
}

#[gpui::test]
fn gif_controls_write_their_keys_and_apply_live(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    if !install_giphy(cx, &paths) {
        return;
    }
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    assert!(
        vcx.debug_bounds("settings-gif-giphy-enabled").is_some(),
        "the GIPHY row is drawn"
    );
    assert!(vcx.debug_bounds("settings-gif-giphy-key").is_some());
    assert!(vcx.debug_bounds("settings-gif-giphy-save").is_some());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-uninstall").is_some(),
        "an installed plugin offers Uninstall"
    );
    assert!(
        vcx.debug_bounds("settings-gif-klipy-install").is_some(),
        "a missing plugin offers Install"
    );
    // The installed card names its version and what the plugin may do.
    assert!(vcx.debug_bounds("settings-gif-giphy-version").is_some());
    assert!(vcx.debug_bounds("settings-gif-giphy-chip-0").is_some());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-update").is_none(),
        "the installed package is the catalog's"
    );
    assert!(
        vcx.debug_bounds("settings-gif-klipy-version").is_none(),
        "a missing plugin has no version"
    );
    click(vcx, "settings-gif-giphy-enabled");
    click(vcx, "settings-gif-rating-g");
    click(vcx, "settings-gif-send-link");
    reload(vcx);
    let s = live(vcx);
    assert!(
        !s.plugins.entry("giphy").is_some_and(|e| e.enabled),
        "the switch turned the installed plugin off"
    );
    assert_eq!(s.gifs.rating, "g");
    assert_eq!(s.gifs.send_as, settings::GifSendAs::Link);
}

#[gpui::test]
fn calls_controls_write_their_keys_and_apply_live(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-ring");
    click(vcx, "settings-calls-ringtone-none");
    click(vcx, "settings-calls-join-browser");
    click(vcx, "settings-calls-mute");
    reload(vcx);
    let s = live(vcx);
    assert!(!s.calls.ring);
    assert_eq!(s.calls.ringtone, "none");
    assert_eq!(s.calls.join_with, JoinWith::Browser);
    assert!(!s.calls.mute_on_join);
    click(vcx, "settings-calls-join-native");
    reload(vcx);
    assert_eq!(live(vcx).calls.join_with, JoinWith::Native);
}

#[gpui::test]
fn calls_device_pickers_save_the_choice(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        cx.set_global(parla::call_manager::DeviceLister(std::sync::Arc::new(
            || {
                (
                    vec!["Built-in Microphone".into(), "USB Mic".into()],
                    vec!["Built-in Speakers".into()],
                )
            },
        )))
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    // Closed, the selects show the system default without listing devices.
    assert!(vcx.debug_bounds("settings-calls-input-1").is_none());
    click(vcx, "settings-calls-input");
    click(vcx, "settings-calls-input-1");
    click(vcx, "settings-calls-output");
    click(vcx, "settings-calls-output-0");
    reload(vcx);
    let s = live(vcx);
    assert_eq!(s.calls.input_device.as_deref(), Some("USB Mic"));
    assert_eq!(s.calls.output_device.as_deref(), Some("Built-in Speakers"));
    click(vcx, "settings-calls-input");
    click(vcx, "settings-calls-input-default");
    reload(vcx);
    assert_eq!(live(vcx).calls.input_device, None);
}

/// A fake device list for the Calls page selects.
fn fake_devices(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(parla::call_manager::DeviceLister(std::sync::Arc::new(
            || {
                (
                    vec!["Built-in Microphone".into(), "USB Mic".into()],
                    vec!["Built-in Speakers".into()],
                )
            },
        )))
    });
}

#[gpui::test]
fn device_select_floats_over_the_page(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    let trigger = vcx.debug_bounds("settings-calls-input").unwrap();
    let next = vcx.debug_bounds("settings-calls-output").unwrap();
    click(vcx, "settings-calls-input");
    assert_eq!(
        vcx.debug_bounds("settings-calls-output").unwrap(),
        next,
        "the next row does not move while the list is open"
    );
    assert_eq!(
        vcx.debug_bounds("settings-calls-input").unwrap(),
        trigger,
        "nor does the trigger"
    );
    let list = vcx
        .debug_bounds("settings-calls-input-list")
        .expect("the list is drawn");
    assert!(
        list.top() >= trigger.bottom(),
        "under the trigger: {list:?}"
    );
    assert!(
        list.bottom() > next.top(),
        "it covers the next row instead of pushing it: {list:?} {next:?}"
    );
}

#[gpui::test]
fn device_select_closes_on_outside_click_escape_and_trigger(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    let trigger = vcx.debug_bounds("settings-calls-input").unwrap();
    click(vcx, "settings-calls-input");
    assert!(vcx.debug_bounds("settings-calls-input-1").is_some(), "open");
    // A press on the page well left of the select, over the section text.
    let outside = gpui::point(trigger.left() - gpui::px(240.), trigger.top());
    vcx.simulate_click(outside, Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-calls-input-1").is_none(),
        "an outside click closes it"
    );
    click(vcx, "settings-calls-input");
    assert!(vcx.debug_bounds("settings-calls-input-1").is_some());
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-calls-input-1").is_none(),
        "Escape closes it"
    );
    click(vcx, "settings-calls-input");
    click(vcx, "settings-calls-input");
    assert!(
        vcx.debug_bounds("settings-calls-input-1").is_none(),
        "a second click on the trigger closes it"
    );
}

#[gpui::test]
fn device_select_options_follow_the_trigger_in_tab_order(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-input");
    // Default, then the first device.
    vcx.simulate_keystrokes("tab tab enter");
    vcx.run_until_parked();
    reload(vcx);
    assert_eq!(
        live(vcx).calls.input_device.as_deref(),
        Some("Built-in Microphone")
    );
    assert!(
        vcx.debug_bounds("settings-calls-input-1").is_none(),
        "a pick closes it"
    );
}

#[gpui::test]
fn device_select_list_takes_the_click_over_the_row_below(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    let speaker = vcx.debug_bounds("settings-calls-output").unwrap().center();
    click(vcx, "settings-calls-input");
    // The option drawn over the Speaker trigger.
    let id = [
        "settings-calls-input-default",
        "settings-calls-input-0",
        "settings-calls-input-1",
    ]
    .into_iter()
    .find(|id| vcx.debug_bounds(id).is_some_and(|b| b.contains(&speaker)))
    .expect("an option covers the Speaker trigger");
    vcx.simulate_click(speaker, Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-calls-output-list").is_none(),
        "the Speaker select stays closed"
    );
    assert!(
        vcx.debug_bounds("settings-calls-input-list").is_none(),
        "the pick closes the list"
    );
    reload(vcx);
    let want = match id {
        "settings-calls-input-0" => Some("Built-in Microphone"),
        "settings-calls-input-1" => Some("USB Mic"),
        _ => None,
    };
    assert_eq!(
        live(vcx).calls.input_device.as_deref(),
        want,
        "{id} applied"
    );
}

fn input_open(vcx: &mut VisualTestContext) -> bool {
    vcx.debug_bounds("settings-calls-input-list").is_some()
}

/// The trigger has the focus: Enter on it opens the list again.
fn assert_trigger_focused(vcx: &mut VisualTestContext, after: &str) {
    assert!(!input_open(vcx), "closed after {after}");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(input_open(vcx), "the trigger has the focus after {after}");
}

#[gpui::test]
fn device_select_gives_the_focus_back_to_its_trigger(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-input");
    vcx.simulate_keystrokes("down escape");
    vcx.run_until_parked();
    assert_trigger_focused(vcx, "Escape");
    vcx.simulate_keystrokes("down down enter");
    vcx.run_until_parked();
    assert_trigger_focused(vcx, "an Enter pick");
    click(vcx, "settings-calls-input-1");
    assert_trigger_focused(vcx, "a mouse pick");
    reload(vcx);
    assert_eq!(live(vcx).calls.input_device.as_deref(), Some("USB Mic"));
}

#[gpui::test]
fn device_select_up_and_shift_tab_walk_back_to_the_trigger(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-input");
    // Down to the last option, Up back to the trigger: the list stays open.
    vcx.simulate_keystrokes("down down down up up up");
    vcx.run_until_parked();
    assert!(input_open(vcx), "Up walks the options without closing");
    // Shift-Tab on the trigger leaves the select and closes it; on an
    // option it would only move the focus.
    vcx.simulate_keystrokes("shift-tab");
    vcx.run_until_parked();
    assert!(!input_open(vcx), "Up reached the trigger");

    click(vcx, "settings-calls-input");
    vcx.simulate_keystrokes("down down shift-tab shift-tab");
    vcx.run_until_parked();
    assert!(
        input_open(vcx),
        "Shift-Tab walks the options without closing"
    );
    vcx.simulate_keystrokes("shift-tab");
    vcx.run_until_parked();
    assert!(!input_open(vcx), "Shift-Tab reached the trigger");
    reload(vcx);
    assert_eq!(live(vcx).calls.input_device, None, "nothing picked");
}

#[gpui::test]
fn device_select_tab_past_the_last_option_closes_it(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    fake_devices(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-input");
    // Default, Built-in, USB: three options, then past the last.
    vcx.simulate_keystrokes("tab tab tab");
    vcx.run_until_parked();
    assert!(input_open(vcx), "still on the last option");
    vcx.simulate_keystrokes("tab");
    vcx.run_until_parked();
    assert!(!input_open(vcx), "Tab past the last option closes it");
    reload(vcx);
    assert_eq!(live(vcx).calls.input_device, None, "nothing picked");
}

#[gpui::test]
fn keyboard_reaches_a_calls_switch(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    // Header search, header button, the nav (11 pages), then the ring switch.
    vcx.simulate_keystrokes(&"tab ".repeat(14));
    vcx.simulate_keystrokes("space");
    reload(vcx);
    assert!(!live(vcx).calls.ring);
}

#[gpui::test]
fn storage_steppers_write_their_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Workspaces);
    click(vcx, "settings-cache-mb-inc");
    click(vcx, "settings-retention-dec");
    reload(vcx);
    let s = live(vcx);
    assert_eq!(s.storage.cache_mb, 16);
    assert_eq!(s.storage.retention_days, 30);
}

#[gpui::test]
fn clear_cache_asks_first(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Workspaces);
    click(vcx, "settings-clear-cache");
    draw(vcx);
    assert!(
        vcx.debug_bounds("confirm-ok").is_some(),
        "a confirmation is shown"
    );
    answer(vcx, false);
    assert!(vcx.debug_bounds("confirm-ok").is_none(), "cancel closes it");
}

#[gpui::test]
fn advanced_steppers_write_their_keys_and_apply_live(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Advanced);
    click(vcx, "settings-image-cache-inc");
    click(vcx, "settings-message-window-inc");
    click(vcx, "settings-lean-dec");
    reload(vcx);
    let s = live(vcx);
    assert_eq!(s.performance.image_cache_mb, 64);
    assert_eq!(s.performance.message_window, 500);
    assert_eq!(s.performance.lean_after_minutes, 5);
}

#[gpui::test]
fn the_log_section_sets_the_level_and_offers_logs_and_diagnostics(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Advanced);
    assert!(vcx.debug_bounds("settings-open-logs").is_some());
    assert!(vcx.debug_bounds("settings-export-diagnostics").is_some());
    assert_eq!(live(vcx).log.level, settings::LogLevel::Info);
    click(vcx, "settings-log-debug");
    reload(vcx);
    assert_eq!(live(vcx).log.level, settings::LogLevel::Debug);
    click(vcx, "settings-log-error");
    reload(vcx);
    assert_eq!(live(vcx).log.level, settings::LogLevel::Error);
}

#[gpui::test]
fn reset_settings_asks_then_restores_the_template(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, r#"{ "density": "cozy" }"#).unwrap();
    let (_view, vcx) = open_on(cx, &paths, Page::Advanced);
    reload(vcx);
    click(vcx, "settings-reset-settings");
    draw(vcx);
    assert!(vcx.debug_bounds("confirm-ok").is_some());
    answer(vcx, false);
    reload(vcx);
    assert_eq!(
        live(vcx).density,
        settings::Density::Cozy,
        "cancel keeps it"
    );

    click(vcx, "settings-reset-settings");
    answer(vcx, true);
    reload(vcx);
    assert_eq!(live(vcx).density, settings::Density::Compact);
    let text = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(text.contains("//"), "the commented template: {text}");
}

/// A sign-in that only records which workspaces were signed out.
struct RecordingSignIn {
    outs: std::rc::Rc<std::cell::RefCell<Vec<WorkspaceKey>>>,
}

impl components::sign_in::SignIn for RecordingSignIn {
    fn provider_name(&self) -> String {
        "Fake".into()
    }
    fn notice(&self) -> Vec<components::sign_in::SignInText> {
        vec![]
    }
    fn options(&self) -> Vec<components::sign_in::SignInOption> {
        vec![]
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: futures::channel::mpsc::UnboundedSender<components::workspace_picker::RefreshStep>,
        _: &mut gpui::Window,
        _: &mut gpui::App,
    ) -> gpui::Task<Result<components::sign_in::SignInResult, components::sign_in::SignInError>>
    {
        gpui::Task::ready(Err(components::sign_in::SignInError::Failed(
            components::sign_in::SignInText::Plain("unused".into()),
        )))
    }
    fn sign_out(&self, ws: &WorkspaceKey, _: &mut gpui::App) -> gpui::Task<Result<(), String>> {
        self.outs.borrow_mut().push(ws.clone());
        gpui::Task::ready(Ok(()))
    }
}

type Outs = std::rc::Rc<std::cell::RefCell<Vec<WorkspaceKey>>>;

/// The Workspaces page over three running workspaces and the main window.
fn accounts_env(
    cx: &mut TestAppContext,
) -> (support::Env, gpui::Entity<parla::root_view::RootView>) {
    accounts_env_with(cx).0
}

fn accounts_env_with(
    cx: &mut TestAppContext,
) -> (
    (support::Env, gpui::Entity<parla::root_view::RootView>),
    Outs,
) {
    let mut e = support::env(cx, "{}");
    let outs: Outs = Default::default();
    e.registry
        .add_sign_in(std::rc::Rc::new(RecordingSignIn { outs: outs.clone() }));
    let dirs = parla::removal::AppDirs {
        data: e.data.clone(),
        cache: e.cache.clone(),
    };
    cx.update(|cx| {
        cx.set_global(dirs);
        i18n::gpui::set_pref(cx, LocalePref::Code("en".parse().unwrap()));
    });
    let r = e.registry.clone();
    let st: std::sync::Arc<dyn store::Store> = std::sync::Arc::new(store::MemoryStore::default());
    let (root, rcx) =
        cx.add_window_view(|window, cx| parla::root_view::RootView::new(&r, st, window, cx));
    // The accounts start on their own threads; every settings-page test needs
    // them all running before it acts.
    let w = rcx.update(|_, cx| cx.global::<parla::workspaces::WorkspacesHandle>().0.clone());
    support::settle_visual_until(rcx, move |rcx| {
        w.read_with(rcx, |w, cx| w.ready_to_lock(cx))
    });
    ((e, root), outs)
}

fn settle(vcx: &mut VisualTestContext) {
    for _ in 0..30 {
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn open_accounts<'a>(cx: &'a mut TestAppContext, e: &support::Env) -> &'a mut VisualTestContext {
    let path = e.config.join("settings.json");
    let (_view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Workspaces)
    });
    settle(vcx);
    vcx
}

fn drawn(vcx: &mut VisualTestContext, id: &str) -> bool {
    vcx.debug_bounds(Box::leak(id.to_string().into_boxed_str()))
        .is_some()
}

#[gpui::test]
async fn sign_out_signs_that_workspace_out_after_a_confirm(cx: &mut TestAppContext) {
    let ((_e, _root), outs) = accounts_env_with(cx);
    let vcx = open_accounts(cx, &_e);
    click(vcx, "settings-account-1-signout");
    answer(vcx, true);
    settle(vcx);
    assert_eq!(*outs.borrow(), vec![WorkspaceKey::new("fake", "w2")]);
}

#[gpui::test]
async fn clear_cache_rebuilds_every_session_after_a_confirm(cx: &mut TestAppContext) {
    let ((_e, _root), _) = accounts_env_with(cx);
    let vcx = open_accounts(cx, &_e);
    let sessions = vcx.update(|_, cx| {
        cx.global::<parla::workspaces::WorkspacesHandle>()
            .0
            .read(cx)
            .sessions()
            .cloned()
            .collect::<Vec<_>>()
    });
    assert_eq!(sessions.len(), 3);
    let rebuilt: Outs = Default::default();
    for s in &sessions {
        let key = s.read_with(vcx, |s, _| s.state().workspace.clone());
        let sink = rebuilt.clone();
        vcx.update(|_, cx| {
            cx.subscribe(s, move |_, ev: &parla::session::SessionEvent, _| {
                if *ev == parla::session::SessionEvent::Store {
                    sink.borrow_mut().push(key.clone());
                }
            })
            .detach()
        });
    }
    click(vcx, "settings-clear-cache");
    answer(vcx, true);
    // Each rebuild drops a database and recreates it on the store's threads.
    support::settle_visual_until(vcx, |_| {
        let mut got = rebuilt.borrow().clone();
        got.sort();
        got.dedup();
        got.len() == 3
    });
    let mut got = rebuilt.borrow().clone();
    got.sort();
    got.dedup();
    assert_eq!(got.len(), 3, "each session rebuilt its store: {got:?}");
}

#[gpui::test]
async fn a_workspace_status_follows_its_session(cx: &mut TestAppContext) {
    let ((e, _root), _) = accounts_env_with(cx);
    let path = e.config.join("settings.json");
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Workspaces)
    });
    settle(vcx);
    assert!(drawn(vcx, "settings-account-0-connected"));
    let notified = std::rc::Rc::new(std::cell::Cell::new(0));
    let n = notified.clone();
    vcx.update(|_, cx| cx.observe(&view, move |_, _| n.set(n.get() + 1)).detach());

    // A new message is not a reason to redraw the Settings window.
    e.providers[0].push_event(domain::ProviderEvent::MessagePosted(
        domain::test_support::msg("D1", "2.000000", "later"),
    ));
    settle(vcx);
    assert_eq!(notified.get(), 0, "no redraw for a message");

    e.providers[0].push_event(domain::ProviderEvent::SessionExpired);
    settle(vcx);
    assert!(notified.get() > 0, "the session change redraws the page");
    assert!(drawn(vcx, "settings-account-0-expired"));
    assert!(drawn(vcx, "settings-account-0-signin"));
}

#[gpui::test]
async fn workspaces_list_signs_out_and_deletes_only_after_a_confirm(cx: &mut TestAppContext) {
    let (e, _root) = accounts_env(cx);
    let vcx = open_accounts(cx, &e);
    assert!(drawn(vcx, "settings-add-workspace"), "Add workspace");
    assert!(drawn(vcx, "settings-accounts-export"), "Export diagnostics");
    for i in 0..3 {
        assert!(
            drawn(vcx, &format!("settings-account-{i}-signout")),
            "row {i}"
        );
    }
    click(vcx, "settings-account-1-signout");
    draw(vcx);
    assert!(
        vcx.debug_bounds("confirm-ok").is_some(),
        "sign out asks first"
    );
    answer(vcx, false);
    assert_eq!(e.registry.accounts().len(), 3);

    click(vcx, "settings-delete-all");
    draw(vcx);
    assert!(
        vcx.debug_bounds("confirm-ok").is_some(),
        "delete asks first"
    );
    answer(vcx, false);
    assert!(e.data.exists());

    let quits = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = quits.clone();
    vcx.update(|_, cx| {
        cx.set_global(parla::removal::QuitHook(std::rc::Rc::new(move |_| {
            seen.set(seen.get() + 1)
        })))
    });
    click(vcx, "settings-delete-all");
    draw(vcx);
    // The same dialog as the main window's: the settings row, unticked.
    assert!(vcx.debug_bounds("confirm-checklist-3").is_some());
    assert!(vcx.debug_bounds("confirm-extra").is_some());
    answer(vcx, true);
    // The removal runs on the background executor: wait for the data dir.
    let (data, q) = (e.data.clone(), quits.clone());
    support::settle_visual_until(vcx, move |_| !data.exists() && q.get() == 1);
    assert!(!e.data.exists());
    assert!(e.config.join("settings.json").exists());
    assert_eq!(quits.get(), 1, "Remove and quit quits");
}

#[gpui::test]
fn a_stepper_at_the_end_of_its_range_does_nothing(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, r#"{ "storage": { "cache_mb": 128 } }"#).unwrap();
    let (_view, vcx) = open_on(cx, &paths, Page::Workspaces);
    reload(vcx);
    let before = std::fs::read_to_string(&paths.settings).unwrap();
    click(vcx, "settings-cache-mb-inc");
    assert_eq!(std::fs::read_to_string(&paths.settings).unwrap(), before);
    click(vcx, "settings-cache-mb-dec");
    reload(vcx);
    assert_eq!(live(vcx).storage.cache_mb, 64);
}

#[test]
fn privacy_changes_name_their_key_and_json_value() {
    let c = |path: Vec<String>, raw: String| (path.join("."), raw);
    let p = PrivacyChange::LockAfterMinutes(15);
    assert_eq!(
        c(p.key_path(), p.raw_json()),
        ("storage.lock_after_minutes".into(), "15".into())
    );
    let p = PrivacyChange::CrashReports(settings::CrashReports::Local);
    assert_eq!(
        c(p.key_path(), p.raw_json()),
        ("crash_reports".into(), "\"local\"".into())
    );
}

#[gpui::test]
fn privacy_rows_set_idle_lock_and_crash_reports(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Workspaces);
    assert_eq!(live(vcx).storage.lock_after_minutes, 0);
    click(vcx, "settings-lock-15");
    click(vcx, "settings-crash-local");
    reload(vcx);
    let s = live(vcx);
    assert_eq!(s.storage.lock_after_minutes, 15);
    assert_eq!(s.crash_reports, settings::CrashReports::Local);
    click(vcx, "settings-lock-off");
    click(vcx, "settings-crash-off");
    reload(vcx);
    let s = live(vcx);
    assert_eq!(s.storage.lock_after_minutes, 0);
    assert_eq!(s.crash_reports, settings::CrashReports::Off);
}

#[test]
fn github_gh_path_writes_the_plugin_exec_setting() {
    let change = PluginChange::exec("github-previewer", "gh", "/example/tools/gh");
    assert_eq!(
        change.path(),
        vec!["plugins", "github-previewer", "exec", "gh"]
    );
    assert_eq!(change.raw_json(), "\"/example/tools/gh\"");

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, "{}").unwrap();
    assert!(change.write(&file).unwrap());
    let text = std::fs::read_to_string(&file).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value["plugins"]["github-previewer"]["exec"]["gh"],
        "/example/tools/gh"
    );

    let clear = PluginChange::exec("github-previewer", "gh", "");
    assert_eq!(clear.raw_json(), "\"\"");
    assert!(clear.write(&file).unwrap());
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(value["plugins"]["github-previewer"]["exec"]["gh"], "");
}

#[test]
fn github_plugin_settings_write_their_keys_and_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    std::fs::write(&file, "{}").unwrap();

    let cases = [
        (
            PluginChange::config_bool("github-previewer", "auto_expand", false),
            "plugins.github-previewer.config.auto_expand",
            "false",
        ),
        (
            PluginChange::config_bool("github-previewer", "show_code", true),
            "plugins.github-previewer.config.show_code",
            "true",
        ),
        (
            PluginChange::config_int("github-previewer", "max_lines", 40, 5, 200).unwrap(),
            "plugins.github-previewer.config.max_lines",
            "40",
        ),
    ];
    for (change, path, raw) in cases {
        assert_eq!(change.path().join("."), path);
        assert_eq!(change.raw_json(), raw);
        assert!(change.write(&file).unwrap(), "{path}");
    }
    assert!(
        PluginChange::config_int("github-previewer", "max_lines", 4, 5, 200).is_none(),
        "below the manifest minimum is not written"
    );
    assert!(
        PluginChange::config_int("github-previewer", "max_lines", 201, 5, 200).is_none(),
        "above the manifest maximum is not written"
    );
    let value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        value["plugins"]["github-previewer"]["config"]["auto_expand"],
        false
    );
    assert_eq!(
        value["plugins"]["github-previewer"]["config"]["show_code"],
        true
    );
    assert_eq!(
        value["plugins"]["github-previewer"]["config"]["max_lines"],
        40
    );
}

#[test]
fn github_permission_block_comes_from_the_manifest() {
    let manifest = official::manifest("github-previewer").expect("catalog manifest");
    let exec = github_exec_lines(&manifest);
    assert_eq!(exec.len(), 7, "one line per allowed argv shape: {exec:?}");
    assert!(exec.contains(&"gh pr view * -R * --json *".to_owned()));
    assert!(exec.contains(&"gh auth status".to_owned()));
    assert!(
        exec.iter().all(|line| line.starts_with("gh ")),
        "no shape runs another program"
    );

    // What it can post is its own list, after the reads, with the free
    // text spelled for a reader instead of `**`.
    let writes = github_exec_write_lines(&manifest, "your text");
    assert_eq!(
        writes,
        [
            "gh pr comment * -R * --body=<your text>",
            "gh pr review * -R * --approve",
            "gh pr review * -R * --approve --body=<your text>",
            "gh pr review * -R * --request-changes --body=<your text>",
            "gh issue create -R * --title=<your text> --body=<your text>",
        ]
    );
    assert!(
        exec.iter().all(|line| !writes.contains(line)),
        "no command is listed as both a read and a write"
    );
    assert!(
        exec.iter()
            .all(|line| !line.contains("comment") && !line.contains("review")),
        "the read list holds no write: {exec:?}"
    );

    let patterns = github_pattern_lines(&manifest);
    assert_eq!(
        patterns.len(),
        6,
        "16 declared patterns collapse to six lines"
    );
    assert!(patterns.contains(&"github.com/*/*/blob/*".to_owned()));
    assert!(patterns.contains(&"gist.github.com/*".to_owned()));
    assert!(
        patterns
            .iter()
            .all(|p| !p.starts_with("github.com/*/*/blob/*/")),
        "no deep blob pattern is printed"
    );
    assert!(
        !patterns.contains(&"gist.github.com/*/*".to_owned()),
        "the two gist shapes share one line"
    );
    assert!(manifest.capabilities.panel);
    assert!(manifest.capabilities.clipboard_write);
    assert!(manifest.capabilities.network.is_empty());

    let settings: Vec<_> = manifest.settings.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(settings, ["auto_expand", "show_code", "max_lines"]);
}

#[gpui::test]
fn github_card_layout_keeps_the_path_block_and_permission_card_readable(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    std::fs::write(
        &paths.settings,
        r#"{"plugins":{"github-previewer":{"enabled":true,"exec":{"gh":"/example/gh"}}}}"#,
    )
    .unwrap();
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();

    let mut bounds = |id| {
        vcx.debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"))
    };
    let card = bounds("settings-plugin-github-card");
    let label = bounds("settings-plugin-gh-path-label");
    let help = bounds("settings-plugin-gh-path-help");
    let row = bounds("settings-plugin-gh-path-row");
    let field = bounds("settings-plugin-gh-path");
    let status = bounds("settings-plugin-gh-status");
    let permissions = bounds("settings-plugin-gh-permissions");
    let install = bounds("settings-plugin-github-install-disabled");
    let writes = bounds("settings-plugin-gh-writes");

    assert!(
        writes.origin.y > permissions.origin.y && writes.bottom() <= permissions.bottom(),
        "the write commands are a group inside the permission block"
    );
    assert!(
        writes.size.height > px(60.0),
        "the sentence and each of the four write commands get a line"
    );
    assert!(label.bottom() <= help.origin.y, "label is above its help");
    assert!(help.bottom() <= row.origin.y, "both sit above the row");
    assert!(
        row.size.width > card.size.width * 0.8,
        "the field, Save and Clear share a full-width row"
    );
    assert!(
        field.size.width > row.size.width * 0.45,
        "the text field is not squeezed by the buttons"
    );
    assert!(status.origin.y >= row.bottom(), "status follows the row");
    assert!(
        permissions.origin.y >= status.bottom(),
        "the permission block follows the status"
    );
    assert!(
        permissions.size.height > px(100.0),
        "every command and pattern gets its own line"
    );
    assert!(
        install.bottom() <= card.bottom(),
        "Install stays in the card"
    );
}

#[test]
fn github_install_follows_the_resolved_gh_path() {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());

    // A relative override is invalid: it cannot fall back to a different gh.
    std::fs::write(
        &paths.settings,
        r#"{"plugins":{"github-previewer":{"exec":{"gh":"relative/gh"}}}}"#,
    )
    .unwrap();
    assert!(
        ExecResolver::new(&paths.settings)
            .resolve("github-previewer", "gh")
            .is_none()
    );

    let gh = dir.path().join("gh");
    std::fs::write(&gh, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let found = serde_json::json!({
        "plugins": {
            "github-previewer": { "exec": { "gh": gh.to_string_lossy() } }
        }
    });
    std::fs::write(&paths.settings, found.to_string()).unwrap();
    assert_eq!(
        ExecResolver::new(&paths.settings).resolve("github-previewer", "gh"),
        Some(gh.canonicalize().unwrap())
    );

    // The manager agrees with the disabled button: without gh it stages no
    // package at all. Skip only when this build has no packaged plugin.
    if official::get("github-previewer")
        .and_then(|o| o.package)
        .is_some()
    {
        let missing = dir.path().join("settings-missing.json");
        std::fs::write(
            &missing,
            r#"{"plugins":{"github-previewer":{"exec":{"gh":"relative/gh"}}}}"#,
        )
        .unwrap();
        let config = ManagerConfig::new(paths.root.join("cache"), missing)
            .with_plugins_dir(paths.plugins_dir.clone())
            .with_store(Arc::new(MemoryAppStore::default()))
            .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
            .with_downloader(Arc::new(OnePackage(Vec::new())));
        let secrets = Arc::new(MemorySecrets::new());
        let manager = PluginManager::with_parts(
            config,
            secrets.clone(),
            secrets,
            Arc::new(parla::plugins::backend::HttpTransport::new()),
        );
        // Refused before downloading, with the reason the card shows.
        let err =
            futures::executor::block_on(manager.prepare_install("github-previewer")).unwrap_err();
        assert_eq!(
            err,
            parla::plugins::InstallFailure::ProgramMissing("gh".into())
        );
    }
}

#[gpui::test]
fn github_install_state_follows_the_resolved_gh(cx: &mut TestAppContext) {
    if official::get("github-previewer")
        .and_then(|o| o.package)
        .is_none()
    {
        return;
    }
    let (_dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    std::fs::write(
        &paths.settings,
        r#"{"plugins":{"github-previewer":{"exec":{"gh":"/example/gh"}}}}"#,
    )
    .unwrap();
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-disabled")
            .is_some(),
        "Install is disabled while gh cannot be resolved"
    );
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-enabled")
            .is_none()
    );

    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        &paths.settings,
        serde_json::json!({
            "plugins": { "github-previewer": { "exec": { "gh": gh.to_string_lossy() } } }
        })
        .to_string(),
    )
    .unwrap();
    reload(vcx);
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-enabled")
            .is_some(),
        "Install is enabled once the path resolves"
    );
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-disabled")
            .is_none()
    );
}

#[gpui::test]
fn invalid_gh_path_shows_an_error_and_writes_nothing(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-plugin-gh-path-row").is_some());

    click(vcx, "settings-plugin-gh-path");
    vcx.simulate_input("relative/gh");
    click(vcx, "settings-plugin-gh-save");
    let text = std::fs::read_to_string(&paths.settings).unwrap_or_default();
    assert!(
        !text.contains("github-previewer"),
        "an invalid path is not saved: {text}"
    );
    assert!(
        vcx.debug_bounds("settings-plugin-gh-path-error").is_some(),
        "the error is shown next to the field"
    );
}

/// A saved path that cannot be used says why as soon as the page opens, and
/// the status names the saved path, not a missing gh.
#[gpui::test]
fn a_saved_unusable_gh_path_says_why(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    std::fs::write(
        &paths.settings,
        r#"{"plugins":{"github-previewer":{"exec":{"gh":"relative/gh"}}}}"#,
    )
    .unwrap();
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-plugin-gh-path-error").is_some(),
        "the reason shows without pressing Save"
    );
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-disabled")
            .is_some()
    );
}

/// The same with a pinned state, as the visual scenario draws it.
#[gpui::test]
fn a_pinned_path_problem_shows_its_reason(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        cx.set_global(GithubExecState {
            detected: None,
            user_path: "gh".into(),
            path_problem: Some(parla::plugins::exec::ExecPathProblem::NotAbsolute),
            installed: false,
            enabled: false,
        })
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    assert!(vcx.debug_bounds("settings-plugin-gh-path-error").is_some());
}

/// Without gh the disabled Install explains itself: a wrapping line under
/// the status says what to do, inside the card.
#[gpui::test]
fn a_missing_gh_explains_the_disabled_install(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        cx.set_global(GithubExecState {
            detected: None,
            user_path: String::new(),
            path_problem: None,
            installed: false,
            enabled: false,
        })
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    let card = vcx
        .debug_bounds("settings-plugin-github-card")
        .expect("card");
    let hint = vcx
        .debug_bounds("settings-plugin-gh-missing-hint")
        .expect("the missing gh hint is drawn");
    assert!(
        hint.right() <= card.right() && hint.origin.x >= card.origin.x,
        "the hint wraps inside the card: {hint:?} in {card:?}"
    );
    let status = vcx.debug_bounds("settings-plugin-gh-status").unwrap();
    assert!(status.right() <= card.right(), "{status:?} in {card:?}");
}

/// Installs the packaged previewer into a memory store with a scripted gh.
/// Returns the store so a test can read the grant after a UI edit.
fn install_github(
    cx: &mut TestAppContext,
    paths: &ConfigPaths,
    gh: &Path,
) -> Option<Arc<MemoryAppStore>> {
    let package = official::get("github-previewer").and_then(|o| o.package)?;
    let bytes = std::fs::read(
        repo_root()
            .join("target/plugins/packages")
            .join(package.file),
    )
    .ok()?;
    let wasm = repo_root().join("target/plugins/github_previewer.wasm");
    if !wasm.is_file() {
        eprintln!("skipped: github_previewer.wasm is missing; run `mise run plugins:build`");
        return None;
    }
    let seed = serde_json::json!({
        "plugins": {
            "github-previewer": {
                "enabled": true,
                "exec": { "gh": gh.to_string_lossy() }
            }
        }
    });
    std::fs::write(&paths.settings, seed.to_string()).unwrap();
    let store = Arc::new(MemoryAppStore::default());
    let config = ManagerConfig::new(paths.root.join("cache"), paths.settings.clone())
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(store.clone())
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")))
        .with_downloader(Arc::new(OnePackage(bytes)));
    let secrets = Arc::new(MemorySecrets::new());
    let manager = PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    );
    if let Err(e) = futures::executor::block_on(manager.install("github-previewer")) {
        eprintln!("skipped: cannot install the previewer: {e:?}");
        return None;
    }
    cx.update(|cx| {
        cx.set_global(manager);
        cx.global_mut::<SettingsStore>().reload();
    });
    Some(store)
}

#[gpui::test]
fn github_card_shows_a_pinned_state_without_a_resolver(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        cx.set_global(GithubExecState {
            detected: Some(PathBuf::from("/usr/local/bin/gh")),
            user_path: String::new(),
            path_problem: None,
            installed: false,
            enabled: false,
        })
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    assert!(
        vcx.debug_bounds("settings-plugin-github-install-enabled")
            .is_some(),
        "a pinned detected path enables Install"
    );
    assert!(
        vcx.debug_bounds("settings-plugin-github-uninstall")
            .is_none()
    );
    assert!(vcx.debug_bounds("settings-plugin-gh-status").is_some());
    assert!(vcx.debug_bounds("settings-plugin-gh-permissions").is_some());
    assert!(vcx.debug_bounds("settings-plugin-gh-auto_expand").is_none());
}

#[gpui::test]
fn github_card_pinned_installed_state_keeps_the_path_field_on_one_line(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let long = "/opt/tools/custom/previewers/stable/bin/gh";
    cx.update(|cx| {
        cx.set_global(GithubExecState {
            detected: Some(PathBuf::from(long)),
            user_path: long.into(),
            path_problem: None,
            installed: true,
            enabled: true,
        })
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    assert!(
        vcx.debug_bounds("settings-plugin-github-uninstall")
            .is_some()
    );
    for id in [
        "settings-plugin-gh-auto_expand",
        "settings-plugin-gh-show_code",
        "settings-plugin-gh-max-lines-dec",
        "settings-plugin-gh-max-lines-inc",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    let field = vcx
        .debug_bounds("settings-plugin-gh-path")
        .expect("the path field is drawn");
    assert!(
        field.size.height <= themes::metrics::LAYOUT_INPUT_MIN + px(1.0),
        "a long path clips instead of wrapping: {field:?}"
    );
}

#[gpui::test]
fn valid_gh_path_regrants_the_installed_plugin(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("gh");
    std::fs::write(&first, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&first, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let Some(store) = install_github(cx, &paths, &first) else {
        return;
    };
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-plugin-github-uninstall")
            .is_some(),
        "installed: Uninstall is offered"
    );
    for id in [
        "settings-plugin-gh-auto_expand",
        "settings-plugin-gh-show_code",
        "settings-plugin-gh-max-lines-dec",
        "settings-plugin-gh-max-lines-inc",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }

    let moved = dir.path().join("moved-gh");
    std::fs::write(&moved, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let moved_text = moved.to_string_lossy().into_owned();
    let wanted = moved.canonicalize().unwrap().to_string_lossy().into_owned();
    click(vcx, "settings-plugin-gh-path");
    vcx.simulate_input(&moved_text);
    click(vcx, "settings-plugin-gh-save");
    support::settle_visual_until(vcx, move |_| {
        futures::executor::block_on(store.grants("github-previewer"))
            .map(|rows| format!("{rows:?}").contains(&wanted))
            .unwrap_or(false)
    });
    reload(vcx);
    assert_eq!(
        live(vcx)
            .plugins
            .entry("github-previewer")
            .and_then(|e| e.exec.get("gh").cloned()),
        Some(moved_text)
    );
    assert!(
        vcx.debug_bounds("settings-plugin-gh-status").is_some(),
        "the resolved path is shown"
    );
}

/// The Plugins page's "Open plugins folder" (board SettingsPlugins) is drawn;
/// the folder it shows is made beside settings.json when missing.
#[gpui::test]
fn plugins_page_opens_the_plugins_folder(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("settings-open-plugins-folder").is_some(),
        "the button is drawn"
    );
    assert!(!paths.plugins_dir.exists());
    let dir = parla::settings_window::plugins_folder(&paths.settings).unwrap();
    assert_eq!(dir, paths.plugins_dir);
    assert!(dir.is_dir(), "the folder is made");
}

/// A plugin that stopped shows the board's stopped block on its card: the
/// reason with its memory cap and View log, Disable and Restart. Disable
/// writes the same `enabled` key as the switch; Restart clears the stop.
#[gpui::test]
fn a_stopped_plugin_card_offers_view_log_disable_and_restart(cx: &mut TestAppContext) {
    use plugin_host::lifecycle::FailureReason;

    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        serde_json::json!({ "plugins": { "github-previewer": { "enabled": true } } }).to_string(),
    )
    .unwrap();
    empty_plugin_manager(cx, &paths);
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
        cx.set_global(GithubExecState {
            detected: Some(PathBuf::from("/usr/local/bin/gh")),
            user_path: String::new(),
            path_problem: None,
            installed: true,
            enabled: true,
        });
        cx.global::<PluginManager>().record_stop(
            "github-previewer",
            FailureReason::MemoryLimit,
            16,
        );
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    draw(vcx);
    for id in [
        "settings-plugin-github-previewer-stopped",
        "settings-plugin-github-previewer-view-log",
        "settings-plugin-github-previewer-disable",
        "settings-plugin-github-previewer-restart",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }

    click(vcx, "settings-plugin-github-previewer-disable");
    reload(vcx);
    assert_eq!(
        live(vcx)
            .plugins
            .entry("github-previewer")
            .map(|e| e.enabled),
        Some(false),
        "Disable turns the plugin's setting off"
    );
    assert_eq!(
        vcx.update(|_, cx| cx.global::<PluginManager>().last_stop("github-previewer")),
        None
    );
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-plugin-github-previewer-stopped")
            .is_none()
    );

    // Restart forgets the stop, so the block goes.
    vcx.update(|_, cx| {
        cx.global::<PluginManager>()
            .record_stop("github-previewer", FailureReason::Crashed, 16)
    });
    vcx.update(|_, cx| cx.refresh_windows());
    draw(vcx);
    click(vcx, "settings-plugin-github-previewer-restart");
    assert_eq!(
        vcx.update(|_, cx| cx.global::<PluginManager>().last_stop("github-previewer")),
        None
    );
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-plugin-github-previewer-stopped")
            .is_none()
    );
}

/// The Calls page has "Test sound" under the output device (board
/// SettingsCalls).
#[gpui::test]
fn calls_page_offers_a_test_sound(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let output = vcx
        .debug_bounds("settings-calls-output")
        .expect("output row");
    let test = vcx
        .debug_bounds("settings-calls-test-sound")
        .expect("the test sound button");
    assert!(test.top() >= output.top(), "under the output device");
}

/// "Install from file…" (board SettingsPlugins) opens the file picker; the
/// picked package shows the install dialog as an unverified file, and
/// Install lists it as its own "Local file" card with Uninstall.
#[gpui::test]
fn install_from_file_opens_the_picker_and_lists_the_local_plugin(cx: &mut TestAppContext) {
    let (dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    let file = crate::plugins_local::write_package(
        dir.path(),
        "standup-notes-0.3.1.parlaplugin",
        crate::plugins_local::LOCAL_MANIFEST,
    );
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    click(vcx, "settings-plugins-install-file");
    vcx.run_until_parked();
    assert!(vcx.did_prompt_for_paths(), "the file picker opens");
    vcx.simulate_path_prompt_response(move |_| Some(vec![file]));
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    let check = vcx.update(|_, cx| {
        view.read(cx)
            .install_dialog()
            .map(|d| d.read(cx).info().check)
    });
    assert_eq!(
        check,
        Some(components::plugin_install::PackageCheck::Unverified),
        "a local file is shown unverified"
    );
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    click(vcx, "plugin-install-confirm");
    support::settle_visual_until(vcx, |vcx| {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.debug_bounds("settings-local-standup-notes-uninstall")
            .is_some()
    });
    assert!(vcx.debug_bounds("settings-local-standup-notes").is_some());
    assert!(
        paths
            .plugins_dir
            .join("standup-notes/0.3.1/plugin.toml")
            .is_file()
    );
}

/// The plugin store's "Install from file…" runs the Plugins page's file
/// flow: the picker opens and the picked package shows the install dialog
/// as an unverified file.
#[gpui::test]
fn the_store_installs_from_a_file_like_the_page(cx: &mut TestAppContext) {
    let (dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    let file = crate::plugins_local::write_package(
        dir.path(),
        "standup-notes-0.3.1.parlaplugin",
        crate::plugins_local::LOCAL_MANIFEST,
    );
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    click(vcx, "settings-plugins-browse");
    assert!(vcx.update(|_, cx| view.read(cx).plugin_browser_open()));
    click(vcx, "plugin-browser-install-file");
    vcx.run_until_parked();
    assert!(vcx.did_prompt_for_paths(), "the file picker opens");
    vcx.simulate_path_prompt_response(move |_| Some(vec![file]));
    let v = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| v.read(cx).install_dialog().is_some())
    });
    let check = vcx.update(|_, cx| {
        view.read(cx)
            .install_dialog()
            .map(|d| d.read(cx).info().check)
    });
    assert_eq!(
        check,
        Some(components::plugin_install::PackageCheck::Unverified)
    );
}

/// A picked file that is not a valid package says why; nothing installs.
#[gpui::test]
fn install_from_file_refuses_a_bad_package(cx: &mut TestAppContext) {
    let (dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    let junk = dir.path().join("junk.parlaplugin");
    std::fs::write(&junk, b"not a package").unwrap();
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    click(vcx, "settings-plugins-install-file");
    vcx.run_until_parked();
    vcx.simulate_path_prompt_response(move |_| Some(vec![junk]));
    support::settle_visual_until(vcx, |vcx| {
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        vcx.debug_bounds("settings-plugins-file-error").is_some()
    });
    assert!(vcx.update(|_, cx| view.read(cx).install_dialog().is_none()));
}

/// The tab order list: Up and Down swap a provider with its neighbour and
/// stop at the ends.
#[test]
fn moving_a_gif_provider_swaps_it_with_its_neighbour() {
    use parla::settings_window::move_provider;
    let list: Vec<String> = ["giphy", "klipy", "my-gifs"].map(String::from).to_vec();
    assert_eq!(
        move_provider(&list, "my-gifs", -1),
        ["giphy", "my-gifs", "klipy"]
    );
    assert_eq!(
        move_provider(&list, "giphy", 1),
        ["klipy", "giphy", "my-gifs"]
    );
    assert_eq!(
        move_provider(&list, "giphy", -1),
        list,
        "the first stays first"
    );
    assert_eq!(
        move_provider(&list, "my-gifs", 1),
        list,
        "the last stays last"
    );
    assert_eq!(move_provider(&list, "nope", 1), list);
}

/// Settings › Plugins lists the picker's tabs in order, My GIFs among them,
/// and the arrows write `gifs.providers`.
#[gpui::test]
fn gif_tab_order_arrows_write_the_providers(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Plugins);
    for id in ["giphy", "klipy", "my-gifs"] {
        let key = Box::leak(format!("settings-gif-order-{id}").into_boxed_str());
        assert!(vcx.debug_bounds(key).is_some(), "{id} is listed");
    }
    click(vcx, "settings-gif-order-my-gifs-up");
    reload(vcx);
    assert_eq!(live(vcx).gifs.providers, ["giphy", "my-gifs", "klipy"]);
    click(vcx, "settings-gif-order-giphy-down");
    reload(vcx);
    assert_eq!(live(vcx).gifs.providers, ["my-gifs", "giphy", "klipy"]);
}

/// The My GIFs folder row shows the chosen folder and Clear removes it.
#[gpui::test]
fn my_gifs_folder_row_shows_and_clears_the_folder(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, r#"{"gifs": {"folder": "/gifs/here"}}"#).unwrap();
    let (view, vcx) = open_on(cx, &paths, Page::Plugins);
    reload(vcx);
    assert_eq!(live(vcx).gifs.folder.as_deref(), Some("/gifs/here"));
    view.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    assert!(vcx.debug_bounds("settings-gif-folder-path").is_some());
    assert!(vcx.debug_bounds("settings-gif-folder-choose").is_some());
    click(vcx, "settings-gif-folder-clear");
    reload(vcx);
    assert_eq!(live(vcx).gifs.folder, None);
    view.update(vcx, |_, cx| cx.notify());
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-gif-folder-clear").is_none(),
        "nothing to clear"
    );
}

/// The picker's tabs follow `gifs.providers`, My GIFs included: without a
/// folder it asks for one, with a folder it lists it.
#[gpui::test]
fn picker_tabs_follow_the_order_with_my_gifs(cx: &mut TestAppContext) {
    use components::gif_picker::{GifSource as _, GifTabState};
    let (_dir, paths) = setup(cx);
    empty_plugin_manager(cx, &paths);
    std::fs::write(
        &paths.settings,
        r#"{"gifs": {"providers": ["my-gifs", "giphy"]}}"#,
    )
    .unwrap();
    cx.update(|cx| cx.global_mut::<SettingsStore>().reload());
    let tabs = cx.update(|cx| {
        let manager = cx.global::<PluginManager>().clone();
        parla::plugins::GifSourceHandle::new(manager).tabs(cx)
    });
    let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_ref()).collect();
    assert_eq!(ids, ["my-gifs", "giphy"]);
    assert_eq!(tabs[0].title.as_ref(), "My GIFs");
    assert_eq!(tabs[0].state, GifTabState::NeedsFolder);

    std::fs::write(
        &paths.settings,
        r#"{"gifs": {"providers": ["giphy", "my-gifs"], "folder": "/gifs/here"}}"#,
    )
    .unwrap();
    cx.update(|cx| cx.global_mut::<SettingsStore>().reload());
    let tabs = cx.update(|cx| {
        let manager = cx.global::<PluginManager>().clone();
        parla::plugins::GifSourceHandle::new(manager).tabs(cx)
    });
    let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_ref()).collect();
    assert_eq!(ids, ["giphy", "my-gifs"]);
    assert_eq!(tabs[1].state, GifTabState::Ready);
}
