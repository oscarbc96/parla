//! The settings panel in the shell: opened from the chrome, it changes the
//! language, theme and notification settings at once and keeps them.

use std::rc::Rc;
use std::sync::Arc;

use domain::ChatProvider;
use domain::test_support::{FakeProvider, member, uid};
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use parla_web::dom::{MemoryStorage, SettingsStorage};
use parla_web::settings_state::SettingsState;
use parla_web::web_settings::WebSettings;
use parla_web::{SettingsPanel, Shell, WebSession};
use settings::{DesktopNotifications, LocaleSetting, ThemeMode};

fn boot(cx: &mut TestAppContext, storage: &Rc<MemoryStorage>) {
    cx.update(|cx| {
        let s: Rc<dyn SettingsStorage> = storage.clone();
        SettingsState::start(
            cx,
            s,
            &[components::catalog(), parla_web::catalog()],
            Some(vec!["en".to_string()]),
        );
        components::init(cx);
    });
}

fn shell<'a>(
    cx: &'a mut TestAppContext,
    storage: &Rc<MemoryStorage>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    boot(cx, storage);
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    let provider: Arc<dyn ChatProvider> = Arc::new(p);
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    cx.add_window_view(|window, cx| Shell::new(session, "w1".into(), window, cx))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_mouse_move(b.center(), None, Modifiers::none());
    cx.simulate_click(b.center(), Modifiers::none());
    draw(cx);
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn say(cx: &mut VisualTestContext, id: &str) -> String {
    cx.update(|_, cx| {
        i18n::gpui::localizer(cx)
            .text(&i18n::LocalizedText::new("web", id))
            .into_owned()
    })
}

fn stored(storage: &MemoryStorage) -> WebSettings {
    WebSettings::decode(storage.read().as_deref()).0
}

#[gpui::test]
fn the_chrome_opens_the_panel_and_escape_closes_it(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
    click(cx, "open-settings");
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_some()));
    draw(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
}

#[gpui::test]
fn changing_the_language_changes_visible_text_at_once(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    assert_eq!(say(cx, "sign-out"), "Sign out");
    click(cx, "open-settings");
    click(cx, "settings-language-es");
    assert_eq!(say(cx, "sign-out"), "Cerrar sesión");
    assert_eq!(
        stored(&storage).locale,
        LocaleSetting::Code("es".into()),
        "saved"
    );
    click(cx, "settings-language-ca");
    assert_eq!(say(cx, "sign-out"), "Tanca la sessió");
}

#[gpui::test]
fn the_mode_and_the_theme_are_separate_choices(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    // Following the system: picking a theme fills its slot and keeps the mode.
    click(cx, "settings-theme-parla-dark");
    let s = stored(&storage);
    assert_eq!(s.theme.mode, ThemeMode::System);
    assert_eq!(s.theme.dark, "Parla Dark");
    // The mode is its own control.
    click(cx, "settings-theme-mode-dark");
    assert_eq!(stored(&storage).theme.mode, ThemeMode::Dark);
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Dark");
    // A fixed mode follows a theme of the other appearance, as on the desktop.
    click(cx, "settings-theme-parla-light");
    let s = stored(&storage);
    assert_eq!(s.theme.mode, ThemeMode::Light);
    assert_eq!(s.theme.light, "Parla Light");
    click(cx, "settings-theme-mode-system");
    assert_eq!(stored(&storage).theme.mode, ThemeMode::System);
}

#[gpui::test]
fn notification_choices_are_kept(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-notify-none");
    click(cx, "settings-notify-preview");
    let s = stored(&storage);
    assert_eq!(s.notifications.desktop, DesktopNotifications::None);
    assert!(!s.notifications.show_preview);
}

#[gpui::test]
fn settings_survive_a_rebuilt_app(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    {
        let (_shell, cx) = shell(cx, &storage);
        click(cx, "open-settings");
        click(cx, "settings-language-es");
        click(cx, "settings-theme-mode-dark");
        click(cx, "settings-notify-all");
    }
    // A reload: new state over the same storage; the language is Spanish
    // before any view exists, and the dark theme is the active one.
    boot(cx, &storage);
    let (name, text, now) = cx.update(|cx| {
        (
            themes::ActiveTheme::theme(cx).name.to_string(),
            i18n::gpui::localizer(cx)
                .text(&i18n::LocalizedText::new("web", "sign-out"))
                .into_owned(),
            SettingsState::current(cx),
        )
    });
    assert_eq!(name, "Parla Dark");
    assert_eq!(text, "Cerrar sesión");
    assert_eq!(now.notifications.desktop, DesktopNotifications::All);
}

#[gpui::test]
fn storage_that_throws_still_applies_in_memory(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::unavailable());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-language-es");
    assert_eq!(say(cx, "sign-out"), "Cerrar sesión");
    assert_eq!(storage.read(), None);
}

#[gpui::test]
fn a_change_made_in_another_tab_is_picked_up(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    let other = WebSettings {
        locale: LocaleSetting::Code("ca".into()),
        ..WebSettings::default()
    };
    storage.write(&other.encode());
    cx.update(|_, cx| SettingsState::reload(cx));
    assert_eq!(say(cx, "sign-out"), "Tanca la sessió");
}

#[gpui::test]
fn the_close_button_and_a_press_inside_keep_the_panel_as_asked(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    // A press on a control inside the panel does not dismiss it.
    click(cx, "settings-language-es");
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_some()));
    click(cx, "settings-close");
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
}

fn selected(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| SettingsPanel::selected_ids(cx))
}

fn open_with(
    cx: &mut TestAppContext,
    start: impl FnOnce(&mut WebSettings),
) -> (Entity<Shell>, Rc<MemoryStorage>, &mut VisualTestContext) {
    let storage = Rc::new(MemoryStorage::default());
    let mut s = WebSettings::default();
    start(&mut s);
    storage.write(&s.encode());
    let (shell, cx) = shell_in(cx, &storage);
    click(cx, "open-settings");
    (shell, storage, cx)
}

fn shell_in<'a>(
    cx: &'a mut TestAppContext,
    storage: &Rc<MemoryStorage>,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    shell(cx, storage)
}

#[gpui::test]
fn the_chosen_values_are_marked_after_a_change(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    let now = selected(cx);
    for id in [
        "settings-language-system",
        "settings-theme-mode-system",
        "settings-notify-mentions",
        "settings-notify-preview",
    ] {
        assert!(now.iter().any(|s| s == id), "{id} in {now:?}");
    }
    click(cx, "settings-language-es");
    click(cx, "settings-theme-mode-dark");
    click(cx, "settings-notify-none");
    let now = selected(cx);
    assert!(now.iter().any(|s| s == "settings-language-es"), "{now:?}");
    assert!(!now.iter().any(|s| s == "settings-language-system"));
    assert!(now.iter().any(|s| s == "settings-theme-mode-dark"));
    assert!(now.iter().any(|s| s == "settings-theme-parla-dark"));
    assert!(!now.iter().any(|s| s == "settings-theme-parla-light"));
    assert!(now.iter().any(|s| s == "settings-notify-none"));
    assert!(!now.iter().any(|s| s == "settings-notify-mentions"));
}

#[gpui::test]
fn a_press_on_the_backdrop_closes_the_panel(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    let panel = cx.debug_bounds("settings-panel").expect("panel drawn");
    let outside = gpui::point(gpui::px(2.0), panel.origin.y);
    cx.simulate_mouse_move(outside, None, Modifiers::none());
    cx.simulate_click(outside, Modifiers::none());
    draw(cx);
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
}

#[gpui::test]
fn focus_returns_to_the_settings_button_on_close(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    draw(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    let on_button = shell.update_in(cx, |s, window, _| s.settings_button().is_focused(window));
    assert!(on_button, "focus is back on the Settings button");
    // The same after the Close button.
    click(cx, "open-settings");
    click(cx, "settings-close");
    let on_button = shell.update_in(cx, |s, window, _| s.settings_button().is_focused(window));
    assert!(on_button);
}

#[gpui::test]
fn arrow_keys_move_the_selection_and_the_focus_in_a_group(cx: &mut TestAppContext) {
    let (_shell, storage, cx) = open_with(cx, |_| {});
    // The focus starts on the selected language (Follow the browser).
    cx.simulate_keystrokes("right");
    assert_eq!(stored(&storage).locale, LocaleSetting::Code("en".into()));
    cx.simulate_keystrokes("down");
    assert_eq!(stored(&storage).locale, LocaleSetting::Code("es".into()));
    cx.simulate_keystrokes("left");
    cx.simulate_keystrokes("left");
    assert_eq!(stored(&storage).locale, LocaleSetting::System);
    // Wraps round.
    cx.simulate_keystrokes("left");
    assert_eq!(stored(&storage).locale, LocaleSetting::Code("ca".into()));
    cx.simulate_keystrokes("up");
    assert_eq!(stored(&storage).locale, LocaleSetting::Code("es".into()));
}

#[gpui::test]
fn only_the_selected_item_of_a_group_is_a_tab_stop(cx: &mut TestAppContext) {
    let (_shell, storage, cx) = open_with(cx, |s| s.theme.mode = ThemeMode::Dark);
    // One Tab leaves the language group for the mode group, on its selected
    // item (Dark): Left then moves that, not a language.
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("left");
    let s = stored(&storage);
    assert_eq!(s.theme.mode, ThemeMode::Light);
    assert_eq!(s.locale, LocaleSetting::System);
}

#[gpui::test]
fn the_keyboard_reaches_the_notification_controls(cx: &mut TestAppContext) {
    let (shell, storage, cx) = open_with(cx, |_| {});
    // language, mode, light theme, dark theme (System mode), notify level,
    // preview switch.
    for _ in 0..4 {
        cx.simulate_keystrokes("tab");
    }
    cx.simulate_keystrokes("right");
    assert_eq!(
        stored(&storage).notifications.desktop,
        DesktopNotifications::None
    );
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("space");
    assert!(!stored(&storage).notifications.show_preview);
    draw(cx);
    cx.simulate_keystrokes("space");
    assert!(stored(&storage).notifications.show_preview);
    draw(cx);
    cx.simulate_keystrokes("enter");
    assert!(!stored(&storage).notifications.show_preview, "Enter too");
    draw(cx);
    shell.read_with(cx, |s, _| {
        assert!(
            s.settings_panel().is_some(),
            "Enter on the switch keeps the panel open"
        )
    });
    // Escape closes from the switch.
    cx.simulate_keystrokes("escape");
    draw(cx);
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
}

#[gpui::test]
fn escape_closes_from_a_segment(cx: &mut TestAppContext) {
    let (shell, _storage, cx) = open_with(cx, |_| {});
    cx.simulate_keystrokes("tab tab tab");
    cx.simulate_keystrokes("escape");
    draw(cx);
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_none()));
}

#[gpui::test]
fn the_close_button_stays_reachable_in_a_small_window(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    cx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(480.0)));
    click(cx, "open-settings");
    let panel = cx.debug_bounds("settings-panel").expect("panel drawn");
    let close = cx.debug_bounds("settings-close").expect("close drawn");
    assert!(close.bottom() <= gpui::px(480.0), "{close:?}");
    assert!(close.right() <= gpui::px(360.0), "{close:?}");
    assert!(panel.right() <= gpui::px(360.0), "{panel:?}");
    assert!(panel.origin.x >= gpui::px(0.0), "{panel:?}");
    // The body scrolls: the panel is taller than the room it has.
    cx.simulate_keystrokes("escape");
}

#[gpui::test]
fn the_settings_button_fits_the_sidebar_in_every_language(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    draw(cx);
    for lang in ["es", "ca", "en"] {
        cx.update(|_, cx| {
            SettingsState::update(cx, |s| s.locale = LocaleSetting::Code(lang.into()))
        });
        draw(cx);
        let b = cx.debug_bounds("open-settings").expect("button drawn");
        let inner = themes::metrics::layout_sidebar() - themes::metrics::SPACE_5 * 2.0;
        assert!(b.size.width <= inner, "{lang}: {b:?}");
        assert!(b.right() <= themes::metrics::layout_sidebar(), "{lang}");
    }
}

#[gpui::test]
fn newer_settings_are_not_written_over(cx: &mut TestAppContext) {
    let newer = r#"{"version":99,"locale":"es","theme":{"mode":"dark"}}"#;
    let storage = Rc::new(MemoryStorage::default());
    storage.write(newer);
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-language-ca");
    // Applied for this page, not written over what a newer Parla saved.
    assert_eq!(say(cx, "sign-out"), "Tanca la sessió");
    assert_eq!(storage.read().as_deref(), Some(newer));
}

#[gpui::test]
fn corrupt_settings_are_replaced_by_the_first_change(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    storage.write("{not json");
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-language-ca");
    assert_eq!(stored(&storage).locale, LocaleSetting::Code("ca".into()));
}

#[gpui::test]
fn settings_cleared_or_corrupted_elsewhere_fall_back_to_defaults(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-language-es");
    assert_eq!(say(cx, "sign-out"), "Cerrar sesión");
    storage.write("{not json");
    cx.update(|_, cx| SettingsState::reload(cx));
    assert_eq!(say(cx, "sign-out"), "Sign out");
    click(cx, "settings-language-es");
    storage.write("");
    cx.update(|_, cx| SettingsState::reload(cx));
    assert_eq!(say(cx, "sign-out"), "Sign out");
}

#[gpui::test]
fn a_stored_theme_that_is_not_registered_falls_back(cx: &mut TestAppContext) {
    let (_shell, _storage, cx) = open_with(cx, |s| {
        s.theme.mode = ThemeMode::Dark;
        s.theme.dark = "Gone Theme".into();
    });
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert!(!name.is_empty() && name != "Gone Theme");
    let now = selected(cx);
    assert!(!now.iter().any(|s| s.contains("gone")), "{now:?}");
    // Picking a real theme repairs it.
    click(cx, "settings-theme-parla-dark");
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Dark");
}

#[gpui::test]
fn a_page_appearance_change_leaves_a_fixed_mode_alone(cx: &mut TestAppContext) {
    let (_shell, _storage, cx) = open_with(cx, |s| s.theme.mode = ThemeMode::Dark);
    cx.update(|_, cx| {
        SettingsState::follow_appearance(cx, gpui::WindowAppearance::Light);
    });
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Dark");
    // And a theme that follows the system does follow it.
    click(cx, "settings-theme-mode-system");
    cx.update(|_, cx| {
        SettingsState::follow_appearance(cx, gpui::WindowAppearance::Light);
    });
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Light");
}

#[gpui::test]
fn a_write_after_a_newer_value_appeared_does_not_overwrite_it(cx: &mut TestAppContext) {
    // Booted on v1; another tab saves a newer version; no reload ran.
    let storage = Rc::new(MemoryStorage::default());
    boot(cx, &storage);
    let newer = r#"{"version":99,"locale":"es","theme":{"mode":"dark"}}"#;
    storage.write(newer);
    cx.update(|cx| SettingsState::update(cx, |s| s.locale = LocaleSetting::Code("ca".into())));
    assert_eq!(storage.read().as_deref(), Some(newer));
    // Still applied for this page.
    assert_eq!(
        cx.update(|cx| SettingsState::current(cx).locale),
        LocaleSetting::Code("ca".into())
    );
}

#[gpui::test]
fn a_reload_of_a_newer_value_then_a_change_overwrites_nothing(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    boot(cx, &storage);
    let newer = r#"{"version":99,"locale":"es","theme":{"mode":"dark"}}"#;
    storage.write(newer);
    cx.update(SettingsState::reload);
    cx.update(|cx| SettingsState::update(cx, |s| s.locale = LocaleSetting::Code("ca".into())));
    assert_eq!(storage.read().as_deref(), Some(newer));
}

#[gpui::test]
fn a_stored_language_that_is_not_shipped_focuses_the_system_choice(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    cx.update(|_, cx| SettingsState::update(cx, |s| s.locale = LocaleSetting::Code("xx".into())));
    click(cx, "open-settings");
    let panel = shell.read_with(cx, |s, _| s.settings_panel().cloned().expect("open"));
    let focused = cx.update(|window, cx| panel.read(cx).focused_id(window));
    assert_eq!(focused.as_deref(), Some("settings-language-system"));
}

#[gpui::test]
fn the_system_mode_has_a_light_and_a_dark_theme_group(cx: &mut TestAppContext) {
    let (_shell, storage, cx) = open_with(cx, |_| {});
    assert!(cx.debug_bounds("settings-theme-list-light").is_some());
    assert!(cx.debug_bounds("settings-theme-list-dark").is_some());
    assert!(cx.debug_bounds("settings-theme-list").is_none());
    // language, mode, then the light group: Right changes only the light theme.
    cx.simulate_keystrokes("tab tab right");
    let s = stored(&storage);
    assert_eq!(s.theme.light, "Parla High Contrast Light");
    assert_eq!(s.theme.dark, WebSettings::default().theme.dark);
    assert_eq!(s.theme.mode, ThemeMode::System);
    // Each group has exactly one selected item.
    let on = selected(cx);
    let themes = on
        .iter()
        .filter(|s| s.starts_with("settings-theme-parla"))
        .count();
    assert_eq!(themes, 2, "{on:?}");
}

#[gpui::test]
fn a_fixed_mode_has_one_theme_group(cx: &mut TestAppContext) {
    let (_shell, _storage, cx) = open_with(cx, |s| s.theme.mode = ThemeMode::Dark);
    assert!(cx.debug_bounds("settings-theme-list").is_some());
    assert!(cx.debug_bounds("settings-theme-list-light").is_none());
    assert!(cx.debug_bounds("settings-theme-list-dark").is_none());
}

fn small(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (shell, cx) = shell(cx, &storage);
    cx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(480.0)));
    click(cx, "open-settings");
    (shell, cx)
}

#[gpui::test]
fn the_body_scrolls_and_shows_a_cue_when_content_is_below(cx: &mut TestAppContext) {
    let (_shell, cx) = small(cx);
    // The cue needs the body's layout: it shows after the first frames.
    draw(cx);
    draw(cx);
    let body = cx.debug_bounds("parla-dialog-body").expect("body drawn");
    let content = cx.debug_bounds("settings-panel").expect("content drawn");
    assert!(
        body.size.height < content.size.height,
        "{body:?} {content:?}"
    );
    assert!(
        cx.debug_bounds("parla-dialog-more").is_some(),
        "cue while not at the end"
    );
    // Scrolled to the end: the cue goes.
    cx.simulate_event(gpui::ScrollEvent {
        position: body.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-2000.0))),
        ..Default::default()
    });
    draw(cx);
    draw(cx);
    assert!(
        cx.debug_bounds("parla-dialog-more").is_none(),
        "no cue at the end"
    );
}

#[gpui::test]
fn focusing_the_switch_scrolls_it_into_view(cx: &mut TestAppContext) {
    let (shell, cx) = small(cx);
    let body = cx.debug_bounds("parla-dialog-body").expect("body drawn");
    let before = cx.debug_bounds("settings-notify-preview").expect("switch");
    assert!(
        before.bottom() > body.bottom(),
        "starts below the fold: {before:?} {body:?}"
    );
    // language, mode, light, dark, notify level, switch.
    cx.simulate_keystrokes("tab tab tab tab tab");
    draw(cx);
    let body = cx.debug_bounds("parla-dialog-body").expect("body drawn");
    let sw = cx.debug_bounds("settings-notify-preview").expect("switch");
    assert!(
        sw.top() >= body.top() && sw.bottom() <= body.bottom(),
        "{sw:?} in {body:?}"
    );
    shell.read_with(cx, |s, _| assert!(s.settings_panel().is_some()));
    cx.simulate_keystrokes("enter");
    draw(cx);
    shell.read_with(cx, |s, _| {
        assert!(s.settings_panel().is_some(), "Enter keeps it open")
    });
}

#[gpui::test]
fn the_dialog_size_follows_the_viewport(cx: &mut TestAppContext) {
    let (_shell, cx) = small(cx);
    let a = cx.debug_bounds("parla-dialog").expect("dialog");
    assert!(
        a.size.width <= gpui::px(360.0) && a.size.height <= gpui::px(480.0),
        "{a:?}"
    );
    cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    draw(cx);
    let b = cx.debug_bounds("parla-dialog").expect("dialog");
    assert!(b.size.width > a.size.width, "{a:?} -> {b:?}");
    assert!(b.size.height > a.size.height, "{a:?} -> {b:?}");
    assert!(b.size.height <= gpui::px(800.0));
    cx.simulate_resize(gpui::size(gpui::px(320.0), gpui::px(400.0)));
    draw(cx);
    let c = cx.debug_bounds("parla-dialog").expect("dialog");
    assert!(
        c.size.width <= gpui::px(320.0) && c.size.height <= gpui::px(400.0),
        "{c:?}"
    );
}

#[gpui::test]
fn the_cue_shows_at_a_phone_size_without_extra_frames(cx: &mut TestAppContext) {
    // The size of the real narrow screenshot, drawn only as `click` draws.
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    cx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(640.0)));
    click(cx, "open-settings");
    let body = cx.debug_bounds("parla-dialog-body").expect("body drawn");
    let content = cx.debug_bounds("settings-panel").expect("content drawn");
    assert!(
        body.size.height < content.size.height,
        "content is below the fold"
    );
    assert!(cx.debug_bounds("parla-dialog-more").is_some(), "cue shows");
}

#[gpui::test]
fn the_cue_follows_the_room_the_body_has(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(1200.0)));
    click(cx, "open-settings");
    assert!(
        cx.debug_bounds("parla-dialog-more").is_none(),
        "all fits: no cue"
    );
    cx.simulate_resize(gpui::size(gpui::px(360.0), gpui::px(640.0)));
    draw(cx);
    draw(cx);
    assert!(
        cx.debug_bounds("parla-dialog-more").is_some(),
        "squeezed: cue"
    );
    cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(1200.0)));
    draw(cx);
    draw(cx);
    assert!(
        cx.debug_bounds("parla-dialog-more").is_none(),
        "room again: no cue"
    );
}

fn with_notifier(
    cx: &mut TestAppContext,
    permission: parla_web::notify::Permission,
) -> (
    Rc<parla_web::notify::MemoryNotifier>,
    &mut VisualTestContext,
) {
    let page = parla_web::notify::MemoryNotifier::new(permission);
    let p = page.clone();
    cx.update(|cx| parla_web::notify::install(cx, p));
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    (page, cx)
}

#[gpui::test]
fn the_permission_is_asked_only_from_the_button(cx: &mut TestAppContext) {
    use parla_web::notify::{PageNotifier as _, Permission};
    let (page, cx) = with_notifier(cx, Permission::Default);
    assert_eq!(page.requests(), 0, "not at load, not on opening the panel");
    assert!(cx.debug_bounds("settings-notify-allow").is_some());
    click(cx, "settings-notify-allow");
    assert_eq!(page.requests(), 1);
    assert_eq!(page.permission(), Permission::Granted);
    // Answered: the button is gone and the panel says so.
    assert!(cx.debug_bounds("settings-notify-allow").is_none());
}

#[gpui::test]
fn a_denied_or_unsupported_browser_shows_no_button(cx: &mut TestAppContext) {
    use parla_web::notify::Permission;
    for p in [
        Permission::Denied,
        Permission::Unsupported,
        Permission::Granted,
    ] {
        let (page, cx) = with_notifier(cx, p);
        assert!(cx.debug_bounds("settings-notify-allow").is_none(), "{p:?}");
        assert_eq!(page.requests(), 0);
    }
}

#[gpui::test]
fn the_permission_line_and_button_hide_while_notifications_are_off(cx: &mut TestAppContext) {
    use parla_web::notify::Permission;
    let (_page, cx) = with_notifier(cx, Permission::Default);
    assert!(cx.debug_bounds("settings-notify-state").is_some());
    click(cx, "settings-notify-none");
    assert!(cx.debug_bounds("settings-notify-state").is_none());
    assert!(cx.debug_bounds("settings-notify-allow").is_none());
}

#[gpui::test]
fn the_allow_button_is_a_keyboard_stop_in_the_panel(cx: &mut TestAppContext) {
    use parla_web::notify::Permission;
    use parla_web::settings_state::SettingsState;
    let (page, cx) = with_notifier(cx, Permission::Default);
    // Room for the whole panel: a control below the fold is not painted.
    cx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(2400.0)));
    draw(cx);
    draw(cx);
    // language, mode, light, dark, level, preview switch, allow button.
    for _ in 0..6 {
        cx.simulate_keystrokes("tab");
        draw(cx);
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(page.requests(), 1);
    draw(cx);
    // The button is gone and the focus did not fall out of the panel: Space
    // lands on the preview switch.
    assert!(cx.debug_bounds("settings-notify-allow").is_none());
    let before = cx.update(|_, cx| SettingsState::current(cx).notifications.show_preview);
    cx.simulate_keystrokes("space");
    let after = cx.update(|_, cx| SettingsState::current(cx).notifications.show_preview);
    assert_ne!(before, after, "the focus moved to the preview switch");
}
