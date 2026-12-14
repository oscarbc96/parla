//! Settings > Plugins: the "Update plugins automatically" switch reads and
//! writes `plugins.auto_update`, leaving every other key and comment alone.

use crate::plugins_versions::Harness;
use crate::settings_pages::{click, draw, live, reload};

use gpui::{TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::settings_window::{Page, SettingsView};
use settings::SettingsStore;

const SWITCH: &str = "settings-plugins-auto-update";

fn open<'a>(
    cx: &'a mut TestAppContext,
    h: &Harness,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    let paths = h.paths.clone();
    let manager = h.manager();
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

fn file(h: &Harness) -> String {
    std::fs::read_to_string(&h.paths.settings).unwrap()
}

#[gpui::test]
fn auto_update_switch_reflects_setting(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings("{ \"plugins\": { \"auto_update\": true } }\n");
    let (_view, vcx) = open(cx, &h);
    assert!(vcx.debug_bounds(SWITCH).is_some(), "the switch is drawn");
    assert!(live(vcx).plugins.auto_update);
    assert!(
        vcx.debug_bounds("settings-plugins-auto-update-on")
            .is_some(),
        "drawn on"
    );

    h.settings("{ \"plugins\": { \"auto_update\": false } }\n");
    reload(vcx);
    draw(vcx);
    assert!(!live(vcx).plugins.auto_update);
    assert!(
        vcx.debug_bounds("settings-plugins-auto-update-on")
            .is_none(),
        "drawn off"
    );
}

#[gpui::test]
fn auto_update_switch_writes_setting(cx: &mut TestAppContext) {
    let h = Harness::new(&[]);
    h.settings(
        "{\n  // my note\n  \"density\": \"cozy\",\n  \"plugins\": { \"auto_update\": true }\n}\n",
    );
    let (_view, vcx) = open(cx, &h);

    click(vcx, SWITCH);
    reload(vcx);
    draw(vcx);
    assert!(!live(vcx).plugins.auto_update, "{}", file(&h));
    let text = file(&h);
    assert!(text.contains("// my note"), "{text}");
    assert!(text.contains("\"density\": \"cozy\""), "{text}");

    click(vcx, SWITCH);
    reload(vcx);
    assert!(live(vcx).plugins.auto_update, "{}", file(&h));
    assert!(file(&h).contains("// my note"));
}
