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
use parla_web::{Shell, WebSession};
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
    cx.add_window_view(|_, cx| Shell::new(session, "w1".into(), cx))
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
fn changing_the_theme_applies_the_theme(cx: &mut TestAppContext) {
    let storage = Rc::new(MemoryStorage::default());
    let (_shell, cx) = shell(cx, &storage);
    click(cx, "open-settings");
    click(cx, "settings-theme-parla-dark");
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Dark");
    let s = stored(&storage);
    assert_eq!(s.theme.mode, ThemeMode::Dark);
    click(cx, "settings-theme-parla-light");
    let name = cx.update(|_, cx| themes::ActiveTheme::theme(cx).name.to_string());
    assert_eq!(name, "Parla Light");
    click(cx, "settings-theme-system");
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
        click(cx, "settings-theme-parla-dark");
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
    let mut other = WebSettings::default();
    other.locale = LocaleSetting::Code("ca".into());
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
