//! Settings › Plugins: an installed official plugin's card chooses its
//! channel and version. Changing either runs the install consent flow for
//! the new pick; a version that is not the newest is pinned, Unpin clears
//! the pin. The plugin browser and local-file cards show them read-only.
//!
//! The packages are the dummy components of `plugins_versions`: giphy
//! `0.1.0` and `0.1.1`, and the beta `0.2.0-beta.3`.

use crate::plugins_versions::{Harness, install, installed, v};
use crate::settings_pages::{click, draw, live, reload};
use crate::support;

use gpui::{TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::plugins::manager::PluginManager;
use parla::settings_window::{
    GithubExecState, Page, PinnedCatalogPackaged, PinnedPackagedVersion, SettingsView,
};
use settings::{PluginChannel, SettingsStore};

fn open<'a>(
    cx: &'a mut TestAppContext,
    h: &Harness,
    manager: PluginManager,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let paths = h.paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(paths.clone()));
        parla::settings_window::install_host(cx);
        cx.set_global(manager);
    });
    let path = paths.settings.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::Plugins)
    });
    vcx.run_until_parked();
    reload(vcx);
    draw(vcx);
    (view, vcx)
}

/// Installs `version` into the harness' folders and returns the manager that
/// the page uses, with the index loaded.
fn manager_with(h: &Harness, version: &str) -> PluginManager {
    let m = h.manager();
    install(&m, Some(version));
    m
}

fn wait_dialog(vcx: &mut VisualTestContext, view: &gpui::Entity<SettingsView>) {
    let view = view.clone();
    support::settle_visual_until(vcx, move |vcx| {
        vcx.update(|_, cx| view.read(cx).install_dialog().is_some())
    });
}

/// Confirms the open consent dialog and waits for the install to finish.
fn confirm(vcx: &mut VisualTestContext, h: &Harness, m: &PluginManager, want: &str) {
    draw(vcx);
    click(vcx, "plugin-install-confirm");
    let m = m.clone();
    let want = v(want);
    support::settle_visual_until(vcx, move |_| installed(&m) == Some(want.clone()));
    reload(vcx);
    draw(vcx);
    let _ = h;
}

/// The visual scenarios draw the pinned packaged version, not the one in the
/// packaged plugin's manifest, so a plugin release changes no picture.
#[gpui::test]
fn pinned_packaged_version_replaces_the_manifest_one(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    cx.update(|cx| {
        cx.set_global(GithubExecState {
            detected: None,
            user_path: String::new(),
            path_problem: None,
            installed: true,
            enabled: true,
        });
        cx.set_global(PinnedCatalogPackaged);
        cx.set_global(PinnedPackagedVersion(v("7.7.7")));
    });
    let manager = h.manager();
    let (view, vcx) = open(cx, &h, manager);
    let text = vcx.update(|_, cx| view.read(cx).version_select_text("github", cx));
    assert!(
        text.as_deref().is_some_and(|t| t.starts_with("7.7.7")),
        "{text:?}"
    );
}

#[gpui::test]
fn channel_switch_runs_consent_for_new_pick(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true, "channel": "beta" } } }"#);
    let m = h.manager();
    install(&m, None);
    assert_eq!(installed(&m), Some(v("0.2.0-beta.3")));
    let (view, vcx) = open(cx, &h, m.clone());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-channel-stable")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("settings-gif-giphy-channel-beta")
            .is_some()
    );

    // Beta to Stable is a downgrade; it still asks first.
    click(vcx, "settings-gif-giphy-channel-stable");
    wait_dialog(vcx, &view);
    assert!(vcx.debug_bounds("plugin-install-dialog").is_some());
    assert_eq!(
        installed(&m),
        Some(v("0.2.0-beta.3")),
        "nothing before Install"
    );
    confirm(vcx, &h, &m, "0.1.1");
    assert_eq!(
        live(vcx).plugins.entry("giphy").unwrap().channel,
        PluginChannel::Stable
    );
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
}

#[gpui::test]
fn picking_older_version_runs_consent_with_that_version(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    let m = manager_with(&h, "0.1.1");
    let (view, vcx) = open(cx, &h, m.clone());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-unpin").is_none(),
        "not pinned"
    );
    click(vcx, "settings-gif-giphy-version-select");
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-option-0.1.1")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-option-0.2.0-beta.3")
            .is_none(),
        "betas only on the beta channel"
    );
    click(vcx, "settings-gif-giphy-version-option-0.1.0");
    wait_dialog(vcx, &view);
    assert_eq!(installed(&m), Some(v("0.1.1")), "nothing before Install");
    confirm(vcx, &h, &m, "0.1.0");
    assert_eq!(h.entry()["pin"], "0.1.0");
    assert!(
        vcx.debug_bounds("settings-gif-giphy-unpin").is_some(),
        "pinned"
    );
}

#[gpui::test]
fn unpin_clears_pin_and_update_returns(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    let m = manager_with(&h, "0.1.0");
    assert_eq!(h.entry()["pin"], "0.1.0");
    let (_view, vcx) = open(cx, &h, m.clone());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-update").is_none(),
        "pinned to the installed version: no Update offer"
    );
    click(vcx, "settings-gif-giphy-unpin");
    reload(vcx);
    draw(vcx);
    assert!(h.entry().get("pin").is_none(), "{}", h.entry());
    assert!(vcx.debug_bounds("settings-gif-giphy-unpin").is_none());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-update").is_some(),
        "the newer 0.1.1 is offered again"
    );
    assert_eq!(installed(&m), Some(v("0.1.0")), "Unpin installs nothing");
}

#[gpui::test]
fn file_installed_plugin_shows_version_read_only(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    let m = h.manager();
    let file = crate::plugins_local::write_package(
        h.paths.root.as_path(),
        "standup-notes-0.3.1.parlaclientplugin",
        crate::plugins_local::LOCAL_MANIFEST,
    );
    futures::executor::block_on(async {
        m.prepare_file_install(&file).await.unwrap();
        m.commit_file_install(true).await.unwrap();
    });
    let (_view, vcx) = open(cx, &h, m);
    assert!(vcx.debug_bounds("settings-local-standup-notes").is_some());
    assert!(
        vcx.debug_bounds("settings-local-standup-notes-version")
            .is_some()
    );
    for control in [
        "settings-local-standup-notes-channel-stable",
        "settings-local-standup-notes-channel-beta",
        "settings-local-standup-notes-version-select",
        "settings-local-standup-notes-unpin",
    ] {
        assert!(vcx.debug_bounds(control).is_none(), "{control}");
    }
}

#[gpui::test]
fn version_picker_offline_shows_installed_only(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    drop(manager_with(&h, "0.1.1"));
    let offline = h.offline_manager();
    futures::executor::block_on(offline.refresh(&settings::PluginsSettings::default()));
    assert_eq!(installed(&offline), Some(v("0.1.1")));
    let (_view, vcx) = open(cx, &h, offline);
    click(vcx, "settings-gif-giphy-version-select");
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-option-0.1.1")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-option-0.1.0")
            .is_none()
    );
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-offline")
            .is_some()
    );
}

#[gpui::test]
fn closed_label_of_pinned_rollback_is_not_marked_latest(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    let m = manager_with(&h, "0.1.1");
    let (view, vcx) = open(cx, &h, m.clone());
    click(vcx, "settings-gif-giphy-version-select");
    draw(vcx);
    click(vcx, "settings-gif-giphy-version-option-0.1.0");
    wait_dialog(vcx, &view);
    confirm(vcx, &h, &m, "0.1.0");
    draw(vcx);
    let text = vcx.update(|_, cx| view.read(cx).version_select_text("giphy", cx));
    let text = text.unwrap();
    assert!(text.contains("0.1.0"), "{text}");
    assert!(!text.contains("latest"), "{text}");
}

#[gpui::test]
fn browser_shows_channel_and_version_read_only(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    let m = manager_with(&h, "0.1.0");
    let (_view, vcx) = open(cx, &h, m);
    click(vcx, "settings-plugins-browse");
    draw(vcx);
    assert!(vcx.debug_bounds("plugin-browser-giphy-version").is_some());
    for control in [
        "plugin-browser-giphy-channel-stable",
        "plugin-browser-giphy-channel-beta",
        "plugin-browser-giphy-version-select",
        "plugin-browser-giphy-unpin",
    ] {
        assert!(vcx.debug_bounds(control).is_none(), "{control}");
    }
}

#[gpui::test]
fn channel_switch_offline_keeps_pin(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    drop(manager_with(&h, "0.1.0"));
    assert_eq!(h.entry()["pin"], "0.1.0");
    let offline = h.offline_manager();
    futures::executor::block_on(offline.refresh(&settings::PluginsSettings::default()));
    let (view, vcx) = open(cx, &h, offline.clone());
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-offline")
            .is_none()
    );
    click(vcx, "settings-gif-giphy-channel-beta");
    draw(vcx);
    assert_eq!(h.entry()["pin"], "0.1.0", "the pin stays: {}", h.entry());
    assert!(
        h.entry().get("channel").is_none(),
        "nothing to switch to offline, so no channel is saved: {}",
        h.entry()
    );
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-offline")
            .is_some(),
        "the offline line explains it"
    );
    assert!(vcx.update(|_, cx| view.read(cx).install_dialog().is_none()));
    assert_eq!(installed(&offline), Some(v("0.1.0")));
}

#[gpui::test]
fn cancelling_the_consent_dialog_restores_the_channel(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true, "channel": "beta" } } }"#);
    let m = h.manager();
    install(&m, None);
    let (view, vcx) = open(cx, &h, m.clone());
    click(vcx, "settings-gif-giphy-channel-stable");
    wait_dialog(vcx, &view);
    draw(vcx);
    click(vcx, "plugin-install-cancel");
    vcx.run_until_parked();
    reload(vcx);
    draw(vcx);
    assert_eq!(
        live(vcx).plugins.entry("giphy").unwrap().channel,
        PluginChannel::Beta,
        "{}",
        h.entry()
    );
    assert_eq!(h.entry()["channel"], "beta");
    assert_eq!(installed(&m), Some(v("0.2.0-beta.3")));
}

#[gpui::test]
fn controls_stay_laid_out_but_do_nothing_while_an_install_runs(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(r#"{ "plugins": { "giphy": { "enabled": true } } }"#);
    let m = manager_with(&h, "0.1.1");
    let (_view, vcx) = open(cx, &h, m);
    let before = vcx
        .debug_bounds("settings-gif-giphy-version-select")
        .unwrap();
    // The Update-less card still starts an install from a channel switch.
    click(vcx, "settings-gif-giphy-channel-beta");
    draw(vcx);
    let after = vcx
        .debug_bounds("settings-gif-giphy-version-select")
        .unwrap();
    // The label may change (marks follow the channel); the row must not move.
    assert_eq!(
        before.origin.y, after.origin.y,
        "the row does not jump while busy"
    );
    assert_eq!(before.size.height, after.size.height);
    assert_eq!(before.right(), after.right());
    click(vcx, "settings-gif-giphy-version-select");
    draw(vcx);
    assert!(
        vcx.debug_bounds("settings-gif-giphy-version-option-0.1.1")
            .is_none(),
        "the select does not open while an install runs"
    );
}
