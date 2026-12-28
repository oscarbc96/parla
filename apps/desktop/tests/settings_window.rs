//! The Settings window: navigation, the General page and its writes.

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};
use i18n::LocalePref;
use parla::settings_window::{
    AppearanceChange, AppearanceModel, DesktopIcon, GeneralChange, GeneralModel,
    NotificationsChange, NotificationsModel, Page, SettingsView,
};
use settings::{
    Clock, ConfigPaths, Density, DesktopNotifications, DockIcon, InlineImages, LocaleSetting,
    QuietHours, SettingsStore, SidebarSort, ThemeMode, UpdateChannel, Weekday,
};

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
        parla::settings_window::install_host(cx);
    });
    (dir, paths)
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    paths: &ConfigPaths,
) -> (gpui::Entity<SettingsView>, &'a mut VisualTestContext) {
    open_on(cx, paths, Page::General)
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

/// The bounds of `id`, growing the window first when it lies below it: a long
/// page (Appearance with its live preview) lays controls out below the default
/// test window, and a click there would miss.
fn bounds_in_view(vcx: &mut VisualTestContext, id: &'static str) -> gpui::Bounds<gpui::Pixels> {
    let b = vcx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    let viewport = vcx.update(|w, _| w.viewport_size());
    if b.bottom() <= viewport.height {
        return b;
    }
    vcx.simulate_resize(gpui::size(viewport.width, b.bottom() + gpui::px(200.0)));
    vcx.run_until_parked();
    vcx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"))
}

fn click(vcx: &mut VisualTestContext, id: &'static str) {
    let b = bounds_in_view(vcx, id);
    vcx.simulate_click(b.center(), Modifiers::none());
}

fn stored(paths: &ConfigPaths) -> settings::Settings {
    SettingsStore::load(paths.clone()).current().clone()
}

#[test]
fn every_change_names_its_key_and_json_value() {
    let c = |c: GeneralChange| (c.key_path().join("."), c.raw_json());
    assert_eq!(
        c(GeneralChange::Locale(LocaleSetting::System)),
        ("locale".into(), "\"system\"".into())
    );
    assert_eq!(
        c(GeneralChange::Locale(LocaleSetting::Code("es".into()))),
        ("locale".into(), "\"es\"".into())
    );
    assert_eq!(
        c(GeneralChange::LaunchAtLogin(true)),
        ("launch_at_login".into(), "true".into())
    );
    assert_eq!(
        c(GeneralChange::DockIcon(DockIcon::WithWindow)),
        ("dock_icon".into(), "\"with_window\"".into())
    );
    assert_eq!(
        c(GeneralChange::DockIcon(DockIcon::Never)),
        ("dock_icon".into(), "\"never\"".into())
    );
    assert_eq!(
        c(GeneralChange::RestoreWindows(false)),
        ("windows.restore".into(), "false".into())
    );
    assert_eq!(
        c(GeneralChange::Clock(Clock::H12)),
        ("messages.clock".into(), "\"12h\"".into())
    );
    assert_eq!(
        c(GeneralChange::InlineImages(InlineImages::Never)),
        ("messages.inline_images".into(), "\"never\"".into())
    );
    assert_eq!(
        c(GeneralChange::UpdatesCheck(false)),
        ("updates.check".into(), "false".into())
    );
    assert_eq!(
        c(GeneralChange::UpdatesChannel(UpdateChannel::Beta)),
        ("updates.channel".into(), "\"beta\"".into())
    );
    assert_eq!(
        c(GeneralChange::OpenLinks(true)),
        ("links.open_in_parla".into(), "true".into())
    );
}

/// The Links switch writes `links.open_in_parla` where the OS lets Parla
/// handle a provider's link scheme.
#[gpui::test]
fn links_switch_writes_its_key_when_available(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, "{}").unwrap();
    let path = paths.settings.clone();
    let (_view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::General)
            .with_link_handler(parla::link_handler::LinkHandlerStatus::Available)
    });
    vcx.run_until_parked();
    click(vcx, "settings-open-links");
    assert!(stored(&paths).links.open_in_parla);
}

/// Where Parla cannot be the handler the switch says why and does nothing.
#[gpui::test]
fn links_switch_unavailable_shows_why_and_writes_nothing(cx: &mut TestAppContext) {
    use parla::link_handler::{LinkHandlerStatus, Unavailable};
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, "{}").unwrap();
    let path = paths.settings.clone();
    let (_view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::General)
            .with_link_handler(LinkHandlerStatus::Unavailable(Unavailable::Linux))
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-open-links-unavailable")
            .is_some()
    );
    click(vcx, "settings-open-links");
    assert!(!stored(&paths).links.open_in_parla);
}

#[gpui::test]
fn changing_a_control_writes_the_key_through_the_edit_api(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // Comments in the file survive an edit, as with every settings edit.
    std::fs::write(
        &paths.settings,
        "{\n  // my note\n  \"density\": \"cozy\"\n}\n",
    )
    .unwrap();
    let (_view, vcx) = open(cx, &paths);

    click(vcx, "settings-clock-12h");
    click(vcx, "settings-images-never");
    click(vcx, "settings-login");
    click(vcx, "settings-updates-auto");

    let text = std::fs::read_to_string(&paths.settings).unwrap();
    assert!(text.contains("// my note"), "{text}");
    let s = stored(&paths);
    assert_eq!(s.messages.clock, Clock::H12);
    assert_eq!(s.messages.inline_images, InlineImages::Never);
    assert!(s.launch_at_login);
    assert!(!s.updates.check, "the switch was on, so it turned off");
    assert_eq!(s.density, settings::Density::Cozy, "other keys stay");
}

#[gpui::test]
fn update_channel_control_writes_the_channel(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    assert_eq!(stored(&paths).updates.channel, UpdateChannel::Stable);
    click(vcx, "settings-updates-channel-beta");
    assert_eq!(stored(&paths).updates.channel, UpdateChannel::Beta);
    click(vcx, "settings-updates-channel-stable");
    assert_eq!(stored(&paths).updates.channel, UpdateChannel::Stable);
}

#[gpui::test]
fn language_select_writes_the_locale(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    assert!(vcx.debug_bounds("settings-language-es").is_none(), "closed");
    click(vcx, "settings-language");
    click(vcx, "settings-language-es");
    assert_eq!(stored(&paths).locale, LocaleSetting::Code("es".into()));
    click(vcx, "settings-language");
    click(vcx, "settings-language-ca");
    assert_eq!(stored(&paths).locale, LocaleSetting::Code("ca".into()));
    click(vcx, "settings-language");
    click(vcx, "settings-language-system");
    assert_eq!(stored(&paths).locale, LocaleSetting::System);
}

fn language_open(vcx: &mut VisualTestContext) -> bool {
    vcx.debug_bounds("settings-language-list").is_some()
}

#[gpui::test]
fn language_select_floats_and_closes(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    let trigger = vcx.debug_bounds("settings-language").unwrap();
    click(vcx, "settings-language");
    assert!(language_open(vcx), "it opens");
    // A press on the page left of the select, over the section text.
    let outside = gpui::point(trigger.left() - gpui::px(400.), trigger.top());
    vcx.simulate_click(outside, Modifiers::none());
    vcx.run_until_parked();
    assert!(!language_open(vcx), "an outside click closes it");
    click(vcx, "settings-language");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!language_open(vcx), "Escape closes it");
    assert!(
        !paths.settings.exists() || stored(&paths).locale == LocaleSetting::System,
        "nothing picked"
    );
    click(vcx, "settings-language");
    click(vcx, "settings-language-ca");
    assert!(!language_open(vcx), "a pick closes it");
    assert_eq!(stored(&paths).locale, LocaleSetting::Code("ca".into()));
}

#[gpui::test]
fn keyboard_reaches_and_flips_a_switch(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    // Tab stops in order: header search, header button, nav (11), language,
    // login.
    vcx.simulate_keystrokes("tab");
    vcx.simulate_keystrokes(&"tab ".repeat(12));
    vcx.simulate_keystrokes("tab tab enter");
    assert!(stored(&paths).launch_at_login);
}

#[gpui::test]
fn the_page_follows_the_settings_store(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    let read = |vcx: &mut VisualTestContext| vcx.update(|_, cx| GeneralModel::read(cx));
    assert_eq!(read(vcx).clock, Clock::H24);
    std::fs::write(
        &paths.settings,
        r#"{"messages":{"clock":"12h"},"locale":"es"}"#,
    )
    .unwrap();
    vcx.update(|_, cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    let m = read(vcx);
    assert_eq!(m.clock, Clock::H12);
    assert_eq!(m.locale, LocaleSetting::Code("es".into()));
}

#[gpui::test]
fn nav_lists_every_page_and_each_page_is_built(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open(cx, &paths);
    for page in Page::ALL {
        let id: &'static str = Box::leak(format!("settings-nav-{}", page.id()).into_boxed_str());
        assert!(vcx.debug_bounds(id).is_some(), "{id} in the nav");
    }
    assert!(vcx.debug_bounds("settings-open-file").is_some());
    assert!(vcx.debug_bounds("settings-clock-12h").is_some());
    assert!(vcx.debug_bounds("settings-placeholder").is_none());

    click(vcx, "settings-nav-ai");
    assert_eq!(view.read_with(vcx, |v, _| v.page()), Page::Ai);
    assert!(vcx.debug_bounds("settings-placeholder").is_none());
    assert!(vcx.debug_bounds("settings-ai-enabled").is_some());
    assert!(vcx.debug_bounds("settings-clock-12h").is_none());

    click(vcx, "settings-nav-general");
    assert!(vcx.debug_bounds("settings-clock-12h").is_some());
}

#[gpui::test]
fn the_window_is_single_instance(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let path = paths.settings.clone();
    cx.update(|cx| {
        parla::settings_window::open_at(cx, path.clone(), "1.2.3");
        parla::settings_window::open_at(cx, path, "1.2.3");
    });
    cx.run_until_parked();
    let n = cx.update(|cx| cx.windows().len());
    assert_eq!(n, 1, "the second open focuses the first window");
}

// Appearance and Notifications pages.

#[test]
fn appearance_changes_name_their_key_and_json_value() {
    let c = |c: AppearanceChange| (c.key_path().join("."), c.raw_json());
    assert_eq!(
        c(AppearanceChange::ThemeMode(ThemeMode::Dark)),
        ("theme.mode".into(), "\"dark\"".into())
    );
    assert_eq!(
        c(AppearanceChange::ThemeLight("Parla Light".into())),
        ("theme.light".into(), "\"Parla Light\"".into())
    );
    assert_eq!(
        c(AppearanceChange::ThemeDark("My \"Dark\"".into())),
        ("theme.dark".into(), "\"My \\\"Dark\\\"\"".into())
    );
    assert_eq!(
        c(AppearanceChange::Density(Density::Cozy)),
        ("density".into(), "\"cozy\"".into())
    );
    assert_eq!(
        c(AppearanceChange::ReduceMotion(settings::ReduceMotion::On)),
        ("reduce_motion".into(), "\"on\"".into())
    );
    assert_eq!(
        c(AppearanceChange::Accent(settings::AccentPreset::Coral)),
        ("accent_preset".into(), "\"coral\"".into())
    );
    assert_eq!(
        c(AppearanceChange::AppIcon(settings::AppIconStyle::Themed)),
        ("app_icon".into(), "\"themed\"".into())
    );
    assert_eq!(
        c(AppearanceChange::SendKey(settings::SendKey::CmdEnter)),
        ("send_key".into(), "\"cmd_enter\"".into())
    );
    assert_eq!(
        c(AppearanceChange::SidebarUnreads(false)),
        ("sidebar.show_unreads_section".into(), "false".into())
    );
    assert_eq!(
        c(AppearanceChange::SidebarSort(SidebarSort::Recent)),
        ("sidebar.sort".into(), "\"recent\"".into())
    );
    assert_eq!(
        c(AppearanceChange::ShowAvatars(false)),
        ("messages.show_avatars".into(), "false".into())
    );
    assert_eq!(
        c(AppearanceChange::UiFontFamily("Inter".into())),
        ("ui_font_family".into(), "\"Inter\"".into())
    );
    assert_eq!(
        c(AppearanceChange::UiFontSize(15.0)),
        ("ui_font_size".into(), "15.0".into())
    );
    assert_eq!(
        c(AppearanceChange::BufferFontFamily("JetBrains Mono".into())),
        ("buffer_font_family".into(), "\"JetBrains Mono\"".into())
    );
}

#[test]
fn notification_changes_name_their_key_and_json_value() {
    let c = |c: NotificationsChange| (c.key_path().join("."), c.raw_json());
    assert_eq!(
        c(NotificationsChange::Desktop(DesktopNotifications::None)),
        ("notifications.desktop".into(), "\"none\"".into())
    );
    assert_eq!(
        c(NotificationsChange::Keywords(vec![
            "a".into(),
            "b c".into()
        ])),
        ("notifications.keywords".into(), "[\"a\",\"b c\"]".into())
    );
    assert_eq!(
        c(NotificationsChange::Sound("none".into())),
        ("notifications.sound".into(), "\"none\"".into())
    );
    assert_eq!(
        c(NotificationsChange::MentionSound("glass".into())),
        ("notifications.mention_sound".into(), "\"glass\"".into())
    );
    assert_eq!(
        c(NotificationsChange::QuietHours(Some(QuietHours {
            from: "20:00".into(),
            to: "08:00".into(),
            days: vec![Weekday::Mon, Weekday::Sun],
        }))),
        (
            "notifications.quiet_hours".into(),
            "{\"from\":\"20:00\",\"to\":\"08:00\",\"days\":[\"mon\",\"sun\"]}".into()
        )
    );
    assert_eq!(
        c(NotificationsChange::ShowPreview(false)),
        ("notifications.show_preview".into(), "false".into())
    );
    assert_eq!(
        c(NotificationsChange::QuietHours(None)),
        ("notifications.quiet_hours".into(), "null".into())
    );
    assert_eq!(
        c(NotificationsChange::LiveCallRing(false)),
        ("calls.ring".into(), "false".into())
    );
}

#[gpui::test]
fn appearance_controls_write_theme_density_and_sidebar(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    click(vcx, "settings-theme-mode-dark");
    click(vcx, "settings-density-cozy");
    click(vcx, "settings-sidebar-unreads");
    click(vcx, "settings-messages-avatars");
    click(vcx, "settings-sidebar-sort-recent");
    let s = stored(&paths);
    assert_eq!(s.theme.mode, ThemeMode::Dark);
    assert_eq!(s.density, Density::Cozy);
    assert!(!s.sidebar.show_unreads_section, "the switch was on");
    assert!(!s.messages.show_avatars, "the switch was on");
    assert_eq!(s.sidebar.sort, SidebarSort::Recent);
}

#[gpui::test]
fn the_motion_control_writes_reduce_motion(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    assert_eq!(stored(&paths).reduce_motion, settings::ReduceMotion::System);
    click(vcx, "settings-motion-on");
    assert_eq!(stored(&paths).reduce_motion, settings::ReduceMotion::On);
    click(vcx, "settings-motion-off");
    assert_eq!(stored(&paths).reduce_motion, settings::ReduceMotion::Off);
    click(vcx, "settings-motion-system");
    assert_eq!(stored(&paths).reduce_motion, settings::ReduceMotion::System);
}

#[gpui::test]
fn appearance_draws_the_preview_typography_import_card_and_pinned_footer(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    for id in [
        "settings-appearance-preview",
        "settings-theme-import",
        "settings-font-interface",
        "settings-font-code",
        "settings-text-size",
        "settings-messages-avatars",
        "settings-appearance-reset",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
    // The footer is pinned under the scrolling page, left of the preview.
    let page = vcx.debug_bounds("settings-page").expect("the page");
    let reset = vcx.debug_bounds("settings-appearance-reset").unwrap();
    let preview = vcx.debug_bounds("settings-appearance-preview").unwrap();
    assert!(reset.origin.y >= page.origin.y + page.size.height - px(1.0));
    assert!(reset.origin.x + reset.size.width <= preview.origin.x);
    // Other pages have neither.
    click(vcx, "settings-nav-general");
    assert!(vcx.debug_bounds("settings-appearance-preview").is_none());
    assert!(vcx.debug_bounds("settings-appearance-reset").is_none());
    assert!(vcx.debug_bounds("settings-updates-status-row").is_some());
}

#[gpui::test]
fn the_settings_search_filters_the_navigation(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open(cx, &paths);
    assert!(vcx.debug_bounds("settings-nav-general").is_some());
    view.update(vcx, |v, cx| v.set_search_query("key", cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-nav-general").is_none(),
        "General does not match"
    );
    assert!(vcx.debug_bounds("settings-nav-keymap").is_some());
    view.update(vcx, |v, cx| v.set_search_query("", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-nav-general").is_some());
}

#[gpui::test]
fn reset_to_defaults_restores_the_appearance_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{
            "theme": {"mode": "dark"},
            "density": "cozy",
            "accent_preset": "coral",
            "app_icon": "themed",
            "send_key": "cmd_enter",
            "messages": {"show_avatars": false},
            "sidebar": {"show_unreads_section": false, "sort": "recent"},
            "ui_font_family": "Some Font",
            "ui_font_size": 18,
            "buffer_font_family": "Some Mono"
        }"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    click(vcx, "settings-appearance-reset");
    let s = stored(&paths);
    let d = settings::Settings::default();
    assert_eq!(s.theme.mode, d.theme.mode);
    assert_eq!(s.density, d.density);
    assert_eq!(s.accent_preset, d.accent_preset);
    assert_eq!(s.app_icon, d.app_icon);
    assert_eq!(s.send_key, d.send_key);
    assert_eq!(s.messages.show_avatars, d.messages.show_avatars);
    assert_eq!(
        s.sidebar.show_unreads_section,
        d.sidebar.show_unreads_section
    );
    assert_eq!(s.sidebar.sort, d.sidebar.sort);
    assert_eq!(s.ui_font_family, d.ui_font_family);
    assert_eq!(s.ui_font_size, d.ui_font_size);
    assert_eq!(s.buffer_font_family, d.buffer_font_family);
    assert_no_font_keys(&paths);
}

/// A font key left in the file, even at its default, would win over the theme.
#[gpui::test]
fn reset_to_defaults_removes_the_font_keys_so_the_theme_applies(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"ui_font_family": "Inter", "ui_font_size": 14, "buffer_font_family": "Some Mono"}"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    click(vcx, "settings-appearance-reset");
    assert_no_font_keys(&paths);
}

fn assert_no_font_keys(paths: &ConfigPaths) {
    let text = std::fs::read_to_string(&paths.settings).unwrap();
    for key in ["ui_font_family", "ui_font_size", "buffer_font_family"] {
        assert!(
            !text.contains(&format!("\"{key}\"")),
            "{key} is set: {text}"
        );
    }
}

#[gpui::test]
fn the_text_size_slider_writes_the_size_at_the_click(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    let b = bounds_in_view(vcx, "settings-text-size");
    // Far right is the largest size, far left the smallest.
    vcx.simulate_click(
        point(b.origin.x + b.size.width - px(1.0), b.center().y),
        Modifiers::none(),
    );
    assert_eq!(stored(&paths).ui_font_size, settings::UI_FONT_SIZE_RANGE.1);
    let b = bounds_in_view(vcx, "settings-text-size");
    vcx.simulate_click(point(b.origin.x + px(1.0), b.center().y), Modifiers::none());
    assert_eq!(stored(&paths).ui_font_size, settings::UI_FONT_SIZE_RANGE.0);
}

/// The text size the Appearance page shows (the store plus pending edits).
fn shown_size(view: &gpui::Entity<SettingsView>, vcx: &mut VisualTestContext) -> f32 {
    view.read_with(vcx, |v, cx| v.live_settings(cx).ui_font_size)
}

#[gpui::test]
fn the_text_size_slider_follows_a_drag_and_shows_it(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Appearance);
    let (lo, hi) = settings::UI_FONT_SIZE_RANGE;
    let b = bounds_in_view(vcx, "settings-text-size");
    let y = b.center().y;
    vcx.simulate_mouse_down(
        point(b.origin.x + px(1.0), y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(shown_size(&view, vcx), lo, "the press sets the value");
    // The pointer leaves the slider's row: the drag keeps following it.
    let mid = point(b.origin.x + b.size.width * 0.5, y + px(40.0));
    for p in [point(b.origin.x + px(8.0), y), mid] {
        vcx.simulate_mouse_move(p, gpui::MouseButton::Left, Modifiers::none());
        vcx.run_until_parked();
    }
    let at_mid = shown_size(&view, vcx);
    assert!(
        (at_mid - (lo + hi) / 2.0).abs() <= 1.0,
        "{at_mid} is about the middle of {lo}..{hi}"
    );
    let end = point(b.origin.x + b.size.width + px(30.0), y);
    vcx.simulate_mouse_move(end, gpui::MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_up(end, gpui::MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(shown_size(&view, vcx), hi, "past the end clamps to the max");
    assert_eq!(stored(&paths).ui_font_size, hi, "and it is saved");
    // After the release the pointer no longer drags the value.
    vcx.simulate_mouse_move(
        point(b.origin.x, y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(shown_size(&view, vcx), hi);
}

#[gpui::test]
fn the_text_size_slider_steps_with_the_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Appearance);
    let (lo, hi) = settings::UI_FONT_SIZE_RANGE;
    let b = bounds_in_view(vcx, "settings-text-size");
    // A press focuses the slider; the middle gives room to step both ways.
    vcx.simulate_click(b.center(), Modifiers::none());
    let start = shown_size(&view, vcx);
    vcx.simulate_keystrokes("right");
    assert_eq!(shown_size(&view, vcx), start + 1.0);
    vcx.simulate_keystrokes("left left");
    assert_eq!(shown_size(&view, vcx), start - 1.0);
    vcx.simulate_keystrokes("end");
    assert_eq!(shown_size(&view, vcx), hi);
    vcx.simulate_keystrokes("home");
    assert_eq!(shown_size(&view, vcx), lo);
    assert_eq!(stored(&paths).ui_font_size, lo);
}

#[test]
fn text_size_snaps_to_whole_pixels() {
    use components::settings_controls::snap_to;
    assert_eq!(snap_to(14.4, 10.0, 24.0, 1.0), 14.0);
    assert_eq!(snap_to(14.6, 10.0, 24.0, 1.0), 15.0);
    assert_eq!(snap_to(4.0, 10.0, 24.0, 1.0), 10.0);
    assert_eq!(snap_to(30.0, 10.0, 24.0, 1.0), 24.0);
}

#[gpui::test]
fn accent_swatches_and_send_key_write_their_settings_and_apply_live(cx: &mut TestAppContext) {
    use themes::ActiveTheme as _;
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    let before = vcx.update(|_, cx| cx.theme().colors().element_background);
    click(vcx, "settings-accent-coral");
    click(vcx, "settings-send-key-cmd-enter");
    let s = stored(&paths);
    assert_eq!(s.accent_preset, settings::AccentPreset::Coral);
    assert_eq!(s.send_key, settings::SendKey::CmdEnter);
    reload(vcx);
    // The app re-applies the theme when settings change (`app_state`).
    let after = vcx.update(|_, cx| {
        let s = cx.global::<SettingsStore>().current().clone();
        themes::apply(cx, &s);
        cx.theme().colors().element_background
    });
    assert_ne!(before, after, "the accent applied without a restart");
}

#[gpui::test]
fn theme_cards_come_from_the_registry_and_pick_the_theme(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // A user theme in the registry gets its own card.
    cx.update(|cx| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("one.json"),
            include_str!("../../../crates/desktop/themes/tests/fixtures/zed-format-sample.json"),
        )
        .unwrap();
        themes::load_user_themes(&themes::ThemeRegistry::global(cx), dir.path());
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    for id in [
        "settings-theme-parla-light",
        "settings-theme-parla-dark",
        "settings-theme-sample-light",
        "settings-theme-sample-dark",
    ] {
        assert!(vcx.debug_bounds(id).is_some(), "{id} is a card");
    }
    // The mode is System: the pick sets the theme of its appearance only.
    click(vcx, "settings-theme-sample-dark");
    let s = stored(&paths);
    assert_eq!(s.theme.dark, "Sample Dark");
    assert_eq!(s.theme.light, "Parla Light");
    assert_eq!(s.theme.mode, ThemeMode::System);
    // With a pinned mode the other appearance's card pins its mode too.
    click(vcx, "settings-theme-mode-light");
    reload(vcx);
    click(vcx, "settings-theme-parla-dark");
    let s = stored(&paths);
    assert_eq!(s.theme.dark, "Parla Dark");
    assert_eq!(s.theme.mode, ThemeMode::Dark);
}

/// Registers the user themes `(name, declared appearance, background)`.
fn user_themes(cx: &mut TestAppContext, themes: &[(&str, &str, &str)]) {
    cx.update(|cx| {
        let dir = tempfile::tempdir().unwrap();
        for (name, appearance, background) in themes {
            std::fs::write(
                dir.path().join(format!("{name}.json")),
                format!(
                    r#"{{"name":"{name}","themes":[{{"name":"{name}","appearance":"{appearance}","style":{{"background":"{background}"}}}}]}}"#
                ),
            )
            .unwrap();
        }
        themes::load_user_themes(&themes::ThemeRegistry::global(cx), dir.path());
    });
}

/// Whether `id` is drawn between the top and the bottom of `section`.
fn inside(vcx: &mut VisualTestContext, id: &'static str, section: &'static str) -> bool {
    let card = vcx.debug_bounds(id).expect(id);
    let section = vcx.debug_bounds(section).expect(section);
    card.top() >= section.top() && card.bottom() <= section.bottom()
}

#[gpui::test]
fn themes_go_to_the_light_or_dark_row_by_their_background(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // The declared appearance is wrong on purpose: the background decides.
    user_themes(
        cx,
        &[("Ink", "light", "#101010"), ("Paper", "dark", "#fafafa")],
    );
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    for (card, section) in [
        ("settings-theme-parla-light", "settings-theme-section-light"),
        ("settings-theme-parla-dark", "settings-theme-section-dark"),
        ("settings-theme-ink", "settings-theme-section-dark"),
        ("settings-theme-paper", "settings-theme-section-light"),
    ] {
        assert!(inside(vcx, card, section), "{card} is in {section}");
    }
    // A pick in a row sets that row's theme.
    click(vcx, "settings-theme-ink");
    let s = stored(&paths);
    assert_eq!(s.theme.dark, "Ink");
    assert_eq!(s.theme.light, "Parla Light");
}

#[gpui::test]
fn the_row_in_use_says_active(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    // System mode on a light test window.
    assert!(vcx.debug_bounds("settings-theme-active-light").is_some());
    assert!(vcx.debug_bounds("settings-theme-active-dark").is_none());
    click(vcx, "settings-theme-mode-dark");
    reload(vcx);
    assert!(vcx.debug_bounds("settings-theme-active-light").is_none());
    assert!(vcx.debug_bounds("settings-theme-active-dark").is_some());
}

/// Whether card `id` lies wholly within the visible width of `row`.
fn in_row(vcx: &mut VisualTestContext, id: &'static str, row: &'static str) -> bool {
    let card = vcx.debug_bounds(id).expect(id);
    let row = vcx.debug_bounds(row).expect(row);
    card.left() >= row.left() && card.right() <= row.right()
}

#[gpui::test]
fn arrow_keys_move_along_a_row_and_keep_the_card_in_view(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    user_themes(
        cx,
        &["Aa", "Bb", "Cc", "Dd", "Ee"].map(|n| (n, "light", "#ffffff")),
    );
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    let row = "settings-theme-row-light";
    assert!(!in_row(vcx, "settings-theme-ee", row), "off to the right");
    click(vcx, "settings-theme-parla-light");
    // Parla Light, the high contrast theme, then the five user themes.
    for _ in 0..6 {
        vcx.simulate_keystrokes("right");
        vcx.run_until_parked();
    }
    assert!(in_row(vcx, "settings-theme-ee", row), "scrolled to the end");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(stored(&paths).theme.light, "Ee");
    for _ in 0..6 {
        vcx.simulate_keystrokes("left");
        vcx.run_until_parked();
    }
    assert!(
        in_row(vcx, "settings-theme-parla-light", row),
        "scrolled back"
    );
}

#[gpui::test]
fn a_picked_theme_far_along_its_row_is_in_view_on_opening(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    user_themes(
        cx,
        &["Aa", "Bb", "Cc", "Dd", "Ee"].map(|n| (n, "light", "#ffffff")),
    );
    std::fs::write(&paths.settings, r#"{"theme":{"light":"Ee"}}"#).unwrap();
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    assert!(in_row(vcx, "settings-theme-ee", "settings-theme-row-light"));
}

#[gpui::test]
fn a_horizontal_wheel_scrolls_a_theme_row(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    user_themes(
        cx,
        &["Aa", "Bb", "Cc", "Dd", "Ee"].map(|n| (n, "light", "#ffffff")),
    );
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    let card = "settings-theme-parla-light";
    let start = bounds_in_view(vcx, card);
    vcx.simulate_event(gpui::ScrollEvent {
        position: start.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(-100.0), px(0.0))),
        ..Default::default()
    });
    vcx.run_until_parked();
    let moved = vcx.debug_bounds(card).unwrap();
    assert_eq!(moved.left(), start.left() - px(100.0));
}

#[gpui::test]
fn a_scroll_over_a_theme_row_moves_only_its_own_axis(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    user_themes(
        cx,
        &["Aa", "Bb", "Cc", "Dd", "Ee"].map(|n| (n, "light", "#ffffff")),
    );
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    // Shorter than the page, so the page can scroll too.
    let width = vcx.update(|w, _| w.viewport_size()).width;
    vcx.simulate_resize(gpui::size(width, px(600.0)));
    vcx.run_until_parked();
    let card = "settings-theme-parla-light";
    let start = vcx.debug_bounds(card).unwrap();
    let wheel = |vcx: &mut VisualTestContext, x: f32, y: f32| {
        vcx.simulate_event(gpui::ScrollEvent {
            position: start.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(x), px(y))),
            ..Default::default()
        });
        vcx.run_until_parked();
        vcx.debug_bounds(card).unwrap()
    };
    let sideways = wheel(vcx, -100.0, 0.0);
    assert_eq!(sideways.left(), start.left() - px(100.0));
    assert_eq!(sideways.top(), start.top(), "the page stayed");
    let down = wheel(vcx, 0.0, -100.0);
    assert_eq!(down.top(), sideways.top() - px(100.0), "the page scrolled");
    assert_eq!(down.left(), sideways.left(), "the row stayed");
}

#[gpui::test]
fn a_theme_picked_for_the_other_side_also_shows_in_that_row(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // A light background chosen for dark mode (by hand in settings.json).
    user_themes(cx, &[("Paper", "light", "#fafafa")]);
    std::fs::write(&paths.settings, r#"{"theme":{"dark":"Paper"}}"#).unwrap();
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    // The dark row is drawn last, so its copy is the one found.
    assert!(inside(
        vcx,
        "settings-theme-paper",
        "settings-theme-section-dark"
    ));
}

#[gpui::test]
fn new_in_a_row_edits_a_copy_of_that_rows_theme(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Appearance);
    click(vcx, "settings-theme-new-dark");
    assert!(view.read_with(vcx, |v, _| v.theme_editor_open()));
    let meta = view.read_with(vcx, |v, cx| v.theme_editor_meta(cx));
    assert!(meta.contains("parla-dark-custom.json"), "{meta}");
}

#[gpui::test]
fn notification_controls_write_their_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    click(vcx, "settings-desktop-all");
    click(vcx, "settings-sound-none");
    click(vcx, "settings-mention-sound-glass");
    click(vcx, "settings-live-call-ring");
    click(vcx, "settings-quiet");
    let s = stored(&paths);
    assert_eq!(s.notifications.desktop, DesktopNotifications::All);
    assert_eq!(s.notifications.sound, "none", "the sound was on");
    assert_eq!(s.notifications.mention_sound, "glass");
    assert!(!s.calls.ring, "the ring was on");
    let q = s.notifications.quiet_hours.expect("quiet hours on");
    assert_eq!((q.from.as_str(), q.to.as_str()), ("20:00", "08:00"));
    // The fields appear with quiet hours on; the switch turns them off again.
    assert!(vcx.debug_bounds("settings-quiet-from").is_some());
    click(vcx, "settings-quiet");
    assert_eq!(stored(&paths).notifications.quiet_hours, None);
    assert!(vcx.debug_bounds("settings-quiet-from").is_none());
}

#[gpui::test]
fn live_call_ringtone_pill_picks_the_ringtone(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    // Closed: the pill shows the stored ringtone, not the list.
    assert!(
        vcx.debug_bounds("settings-live-calls-ringtone-none")
            .is_none()
    );
    click(vcx, "settings-live-calls-ringtone");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-live-calls-ringtone-none")
            .is_some()
    );
    click(vcx, "settings-live-calls-ringtone-none");
    vcx.run_until_parked();
    reload(vcx);
    assert_eq!(stored(&paths).calls.ringtone, "none");
    assert!(
        vcx.debug_bounds("settings-live-calls-ringtone-none")
            .is_none(),
        "a pick closes the list"
    );
}

#[gpui::test]
fn keywords_are_added_with_enter_and_removed_with_their_chip(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"notifications":{"keywords":["release","tokens"]}}"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    assert!(vcx.debug_bounds("settings-keyword-1").is_some());
    click(vcx, "settings-keyword-input");
    vcx.simulate_input("design review");
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        stored(&paths).notifications.keywords,
        ["release", "tokens", "design review"]
    );
    // A duplicate is not added twice (case aside).
    reload(vcx);
    vcx.simulate_input("RELEASE");
    vcx.simulate_keystrokes("enter");
    assert_eq!(stored(&paths).notifications.keywords.len(), 3);
    click(vcx, "settings-keyword-0");
    assert_eq!(
        stored(&paths).notifications.keywords,
        ["tokens", "design review"]
    );
}

fn vcx_reload(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
}

#[gpui::test]
fn quiet_hours_fields_write_a_valid_time_only(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"notifications":{"quiet_hours":{"from":"20:00","to":"08:00"}}}"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    click(vcx, "settings-quiet-from");
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("9");
    assert_eq!(
        stored(&paths).notifications.quiet_hours.unwrap().from,
        "20:00",
        "9 is not a time yet"
    );
    vcx.simulate_input(":30");
    let q = stored(&paths).notifications.quiet_hours.unwrap();
    assert_eq!((q.from.as_str(), q.to.as_str()), ("09:30", "08:00"));
}

#[gpui::test]
fn a_quick_double_click_toggles_back_before_the_reload(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    // No reload between the clicks: the second one reads what the first wrote.
    click(vcx, "settings-login");
    click(vcx, "settings-login");
    reload(vcx);
    assert!(!stored(&paths).launch_at_login, "on, then off again");
    click(vcx, "settings-updates-auto");
    click(vcx, "settings-updates-auto");
    click(vcx, "settings-updates-auto");
    reload(vcx);
    assert!(!stored(&paths).updates.check, "three flips from on end off");
}

#[gpui::test]
fn the_quick_double_click_holds_on_every_page(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Notifications);
    click(vcx, "settings-sound-none");
    click(vcx, "settings-sound-subtle");
    assert_eq!(stored(&paths).notifications.sound, "subtle");
    click(vcx, "settings-nav-appearance");
    click(vcx, "settings-sidebar-unreads");
    click(vcx, "settings-sidebar-unreads");
    assert!(stored(&paths).sidebar.show_unreads_section);
    assert_eq!(view.read_with(vcx, |v, _| v.page()), Page::Appearance);
}

#[gpui::test]
fn a_settled_reload_drops_the_pending_value_so_file_edits_show(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-login");
    reload(vcx);
    // The file is edited by hand after the reload: the page shows the file.
    std::fs::write(&paths.settings, r#"{"launch_at_login":false}"#).unwrap();
    reload(vcx);
    let m = vcx.update(|_, cx| GeneralModel::read(cx));
    assert!(!m.launch_at_login);
    click(vcx, "settings-login");
    assert!(stored(&paths).launch_at_login, "the switch showed off");
}

#[gpui::test]
fn pages_follow_the_settings_store_live(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Notifications);
    std::fs::write(
        &paths.settings,
        r#"{"density":"cozy","sidebar":{"sort":"recent"},
            "notifications":{"desktop":"none","keywords":["a"],"sound":"none"},
            "calls":{"ring":false}}"#,
    )
    .unwrap();
    reload(vcx);
    // The app refreshes its windows after a reload (`refresh_windows`).
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    let a = vcx.update(|_, cx| AppearanceModel::read(cx));
    assert_eq!(a.density, Density::Cozy);
    assert_eq!(a.sort, SidebarSort::Recent);
    let n = vcx.update(|_, cx| NotificationsModel::read(cx));
    assert_eq!(n.desktop, DesktopNotifications::None);
    assert_eq!(n.keywords, ["a"]);
    assert!(!n.sound_on);
    assert!(!n.live_call_ring);
    assert!(vcx.debug_bounds("settings-keyword-0").is_some());
}

#[gpui::test]
fn a_failed_write_shows_an_error_notice(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    // Not an object: edit_file answers Ok(false).
    std::fs::write(&paths.settings, "[1, 2]").unwrap();
    let (view, vcx) = open(cx, &paths);
    assert!(vcx.debug_bounds("settings-error").is_none());
    click(vcx, "settings-clock-12h");
    assert!(vcx.debug_bounds("settings-error").is_some());
    let text = view.read_with(vcx, |v, _| v.error().map(str::to_string));
    assert!(text.unwrap().contains("not a JSON object"));
    assert_eq!(
        std::fs::read_to_string(&paths.settings).unwrap(),
        "[1, 2]",
        "nothing was written"
    );
    // Leaving the page clears the notice.
    click(vcx, "settings-nav-appearance");
    assert!(vcx.debug_bounds("settings-error").is_none());
}

#[gpui::test]
fn an_unwritable_file_shows_the_io_error(cx: &mut TestAppContext) {
    let (dir, _paths) = setup(cx);
    // The settings path is a folder: reading and writing it fail.
    let folder = dir.path().join("as-folder");
    std::fs::create_dir(&folder).unwrap();
    let f = folder.clone();
    let (view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(f, "1.2.3".into(), Page::Appearance)
    });
    vcx.run_until_parked();
    click(vcx, "settings-density-cozy");
    assert!(vcx.debug_bounds("settings-error").is_some());
    let text = view.read_with(vcx, |v, _| v.error().map(str::to_string));
    assert!(text.unwrap().starts_with("Could not save settings.json"));
}

#[gpui::test]
fn a_type_invalid_file_shows_its_error_and_drops_the_pending_edit(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(&paths.settings, r#"{"density":5}"#).unwrap();
    vcx_reload(cx);
    let (view, vcx) = open(cx, &paths);
    click(vcx, "settings-login");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-error").is_some(),
        "the store error is the page notice"
    );
    let shown = view.read_with(vcx, |v, cx| v.live_settings(cx).launch_at_login);
    assert!(!shown, "the rejected file never reloaded: no overlay");
    let text = view.read_with(vcx, |v, cx| v.notice_text(cx));
    assert!(text.unwrap().contains("density"));
}

#[gpui::test]
fn an_invalid_time_shows_a_text_cue(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"notifications":{"quiet_hours":{"from":"20:00","to":"08:00"}}}"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    assert!(vcx.debug_bounds("settings-quiet-from-hint").is_none());
    click(vcx, "settings-quiet-from");
    vcx.simulate_keystrokes("cmd-a");
    vcx.simulate_input("99");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-quiet-from-hint").is_some());
}

#[gpui::test]
fn keywords_dedupe_with_case_and_padding(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"notifications":{"keywords":["Release","release "," Tokens"]}}"#,
    )
    .unwrap();
    vcx_reload(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    click(vcx, "settings-keyword-input");
    vcx.simulate_input("TOKENS");
    vcx.simulate_keystrokes("enter");
    assert_eq!(stored(&paths).notifications.keywords.len(), 3, "not added");
}

fn quit_row(vcx: &mut VisualTestContext) -> parla::shortcuts::Shortcut {
    vcx.update(|_, cx| {
        parla::shortcuts::current(cx)
            .into_iter()
            .find(|r| r.action == "app::Quit")
            .unwrap()
    })
}

#[gpui::test]
fn keymap_page_lists_searches_records_and_resets(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Keymap);
    assert!(vcx.debug_bounds("settings-placeholder").is_none());
    assert!(vcx.debug_bounds("settings-keymap-table").is_some());
    assert!(vcx.debug_bounds("settings-keymap-open-file").is_some());
    assert!(
        vcx.debug_bounds("settings-keymap-subtitle-code").is_some(),
        "keymap.json is a code span"
    );
    assert!(vcx.debug_bounds("settings-keymap-footer").is_some());
    // The table stops growing so the hint stays in reach, and the count sits
    // inside the search field.
    let rows = vcx
        .debug_bounds("settings-keymap-rows")
        .expect("the rows are drawn");
    assert!(
        rows.size.height <= themes::metrics::LAYOUT_SETTINGS_KEYMAP_TABLE_MAX,
        "{rows:?}"
    );
    let field = vcx
        .debug_bounds("settings-keymap-search")
        .expect("the search field");
    let count = vcx
        .debug_bounds("settings-keymap-count")
        .expect("the action count");
    assert!(count.origin.x > field.origin.x);
    assert!(count.center().x < field.origin.x + field.size.width);
    assert!(
        vcx.debug_bounds("settings-keymap-edit-app::OpenSettings")
            .is_some()
    );

    view.update(vcx, |v, cx| v.set_keymap_query("quit", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-keymap-edit-app::Quit").is_some());
    assert!(
        vcx.debug_bounds("settings-keymap-edit-app::OpenSettings")
            .is_none()
    );
    let default_keys = quit_row(vcx).keystrokes.unwrap();

    click(vcx, "settings-keymap-edit-app::Quit");
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.keymap_recording()),
        Some(("app::Quit".to_string(), None))
    );
    assert!(
        vcx.debug_bounds("settings-keymap-source-editing").is_some(),
        "the Source cell reads Editing while recording"
    );
    vcx.simulate_keystrokes("alt-shift-q");
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.keymap_recording()),
        Some(("app::Quit".to_string(), Some("alt-shift-q".to_string())))
    );
    click(vcx, "settings-keymap-save");
    vcx.run_until_parked();
    let text = std::fs::read_to_string(&paths.keymap).unwrap();
    assert!(text.contains("\"alt-shift-q\": \"app::Quit\""), "{text}");
    assert!(
        text.contains(&format!("\"{default_keys}\": null")),
        "{text}"
    );
    let row = quit_row(vcx);
    assert_eq!(row.keystrokes.as_deref(), Some("alt-shift-q"));
    assert_eq!(row.source, parla::shortcuts::Source::User);
    assert!(view.read_with(vcx, |v, _| v.keymap_recording()).is_none());

    click(vcx, "settings-keymap-reset-app::Quit");
    vcx.run_until_parked();
    let row = quit_row(vcx);
    assert_eq!(row.keystrokes.as_deref(), Some(default_keys.as_str()));
    assert_eq!(row.source, parla::shortcuts::Source::Default);
}

#[gpui::test]
fn search_by_keys_searches_for_the_next_keystroke(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Keymap);
    click(vcx, "settings-keymap-search-by-keys");
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.keymap_key_search_active()));
    // A plain key is captured, not typed or run, and becomes the search.
    vcx.simulate_keystrokes("e");
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, cx| v.keymap_query(cx)), "e");
    assert!(!view.read_with(vcx, |v, _| v.keymap_key_search_active()));
    // Escape stops waiting and keeps the search.
    click(vcx, "settings-keymap-search-by-keys");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |v, _| v.keymap_key_search_active()));
    assert_eq!(view.read_with(vcx, |v, cx| v.keymap_query(cx)), "e");
}

#[gpui::test]
fn keymap_contexts_have_readable_names(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Keymap);
    let mut label = |ctx: Option<&'static str>| {
        vcx.update(|_, cx| {
            let l = i18n::gpui::localizer(cx);
            parla::settings_window::context_label(&l, ctx)
        })
    };
    assert_eq!(label(None), "Anywhere");
    assert_eq!(label(Some("Timeline")), "Message (focused)");
    assert_eq!(label(Some("ThreadPanel && !TextInput")), "Thread");
    assert_eq!(label(Some("TextInput")), "Text input");
    assert_eq!(label(Some("Weird")), "Weird");
}

#[gpui::test]
fn recording_keys_of_another_action_warns_and_escape_cancels(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Keymap);
    let palette = vcx.update(|_, cx| {
        parla::shortcuts::current(cx)
            .into_iter()
            .find(|r| r.action == "app::CommandPalette")
            .and_then(|r| r.keystrokes)
            .unwrap()
    });
    view.update(vcx, |v, cx| v.set_keymap_query("quit", cx));
    vcx.run_until_parked();
    click(vcx, "settings-keymap-edit-app::Quit");
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.keymap_recording()).is_some());
    assert!(vcx.debug_bounds("settings-keymap-conflict").is_none());
    vcx.simulate_keystrokes(&palette);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-keymap-conflict").is_some(),
        "{palette}: {:?}",
        view.read_with(vcx, |v, _| v.keymap_recording())
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.keymap_recording()).is_none());
    assert!(
        !paths.keymap.exists() || std::fs::read_to_string(&paths.keymap).unwrap().trim() == "[]"
    );
}

fn record_quit(view: &gpui::Entity<SettingsView>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| v.set_keymap_query("quit", cx));
    vcx.run_until_parked();
    click(vcx, "settings-keymap-edit-app::Quit");
    vcx.run_until_parked();
}

#[gpui::test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "records cmd; GPUI names that key super off macOS"
)]
fn enter_saves_a_recording_and_two_chords_make_a_sequence(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Keymap);
    record_quit(&view, vcx);
    vcx.simulate_keystrokes("cmd-k cmd-q");
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |v, _| v.keymap_recording()),
        Some(("app::Quit".to_string(), Some("cmd-k cmd-q".to_string())))
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, _| v.keymap_recording()).is_none());
    assert_eq!(quit_row(vcx).keystrokes.as_deref(), Some("cmd-k cmd-q"));
}

#[gpui::test]
fn a_plain_typing_key_for_a_global_action_is_refused(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (view, vcx) = open_on(cx, &paths, Page::Keymap);
    record_quit(&view, vcx);
    vcx.simulate_keystrokes("q");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-keymap-needs-modifier").is_some());
    assert!(vcx.debug_bounds("settings-keymap-save").is_none());
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(
        view.read_with(vcx, |v, _| v.keymap_recording()).is_some(),
        "not saved"
    );
    assert!(
        !paths.keymap.exists()
            || !std::fs::read_to_string(&paths.keymap)
                .unwrap()
                .contains("app::Quit")
    );
}

#[gpui::test]
fn changed_lists_unbound_defaults_and_conflicts_has_a_count(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let quit_keys = cx.update(|cx| {
        parla::shortcuts::current(cx)
            .into_iter()
            .find(|r| r.action == "app::Quit")
            .and_then(|r| r.keystrokes)
            .unwrap()
    });
    std::fs::write(
        &paths.keymap,
        format!(
            r#"[{{ "bindings": {{ "{quit_keys}": null }} }},
               {{ "context": "Timeline", "bindings": {{ "{quit_keys}": "app::Hide" }} }}]"#
        ),
    )
    .unwrap();
    let (_view, vcx) = open_on(cx, &paths, Page::Keymap);
    assert!(
        vcx.debug_bounds("settings-keymap-filter-conflicts")
            .is_some()
    );
    click(vcx, "settings-keymap-filter-changed");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-keymap-reset-app::Quit")
            .is_some()
    );
    assert!(
        vcx.debug_bounds("settings-keymap-edit-app::OpenSettings")
            .is_none()
    );
    click(vcx, "settings-keymap-reset-app::Quit");
    vcx.run_until_parked();
    assert_eq!(
        quit_row(vcx).keystrokes.as_deref(),
        Some(quit_keys.as_str())
    );
}

#[gpui::test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "the Dock and menu bar settings exist on macOS only"
)]
fn restore_windows_and_menu_bar_only_write_their_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open(cx, &paths);
    click(vcx, "settings-restore-windows");
    click(vcx, "settings-dock-never");
    let s = stored(&paths);
    assert!(!s.windows.restore, "the switch was on, so it turned off");
    assert_eq!(s.dock_icon, DockIcon::Never);
}

#[test]
fn the_desktop_icon_section_follows_the_platform() {
    let want = if cfg!(target_os = "macos") {
        DesktopIcon::Dock
    } else if cfg!(target_os = "linux") {
        DesktopIcon::Tray
    } else {
        DesktopIcon::Hidden
    };
    assert_eq!(DesktopIcon::current(), want);
    assert_eq!(
        (
            GeneralChange::Tray(false).key_path().join("."),
            GeneralChange::Tray(false).raw_json()
        ),
        ("tray".into(), "false".into())
    );
}

/// Linux has no Dock: the section is the tray icon switch, which writes `tray`.
#[gpui::test]
fn the_tray_section_switches_the_tray_icon(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let path = paths.settings.clone();
    let (_view, vcx) = cx.add_window_view(move |_, _| {
        parla::settings_window::view_on(path, "1.2.3".into(), Page::General)
            .with_desktop_icon(DesktopIcon::Tray)
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("settings-dock-never").is_none(),
        "no Dock cards"
    );
    click(vcx, "settings-tray");
    assert!(!stored(&paths).tray, "the switch was on, so it turned off");
}

#[gpui::test]
fn preview_switch_and_quiet_weekdays_write_their_keys(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Notifications);
    click(vcx, "settings-preview");
    assert!(!stored(&paths).notifications.show_preview);
    // The day chips come with quiet hours; with none picked every day is lit.
    assert!(vcx.debug_bounds("settings-quiet-day-fri").is_none());
    click(vcx, "settings-quiet");
    assert!(vcx.debug_bounds("settings-quiet-day-fri").is_some());
    // The seven tiles are one group on one line, 32 pt time fields.
    let mon = vcx.debug_bounds("settings-quiet-day-mon").expect("monday");
    let sun = vcx.debug_bounds("settings-quiet-day-sun").expect("sunday");
    assert_eq!(mon.center().y, sun.center().y, "the day tiles share a line");
    assert_eq!(
        vcx.debug_bounds("settings-quiet-from")
            .expect("from field")
            .size
            .height,
        themes::metrics::SPACE_9
    );
    click(vcx, "settings-quiet-day-sat");
    click(vcx, "settings-quiet-day-sun");
    let q = stored(&paths).notifications.quiet_hours.expect("on");
    assert_eq!(
        q.days,
        vec![
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri
        ]
    );
}

#[test]
fn toggling_a_quiet_day_keeps_a_sorted_list_and_never_empties_it() {
    use parla::settings_window::toggle_day;
    use settings::Weekday::*;
    // None picked means every day: the first click leaves the other six.
    assert_eq!(toggle_day(&[], Wed), vec![Mon, Tue, Thu, Fri, Sat, Sun]);
    // Adding keeps week order; all seven is the empty list again.
    assert_eq!(toggle_day(&[Fri, Mon], Wed), vec![Mon, Wed, Fri]);
    assert_eq!(toggle_day(&[Mon, Tue, Wed, Thu, Fri, Sat], Sun), Vec::new());
    // The last day stays.
    assert_eq!(toggle_day(&[Fri], Fri), vec![Fri]);
}

/// Under the built-in high contrast theme the accent presets are shown
/// disabled with a hint, and a click changes nothing.
#[gpui::test]
fn accent_presets_are_disabled_under_high_contrast(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        themes::set_increase_contrast(cx, true);
        let s = cx.global::<SettingsStore>().current().clone();
        themes::apply(cx, &s);
        assert!(!themes::accent_presets_apply(cx));
    });
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    assert!(
        vcx.debug_bounds("settings-accent-high-contrast").is_some(),
        "the hint is drawn"
    );
    click(vcx, "settings-accent-coral");
    assert_eq!(stored(&paths).accent_preset, settings::AccentPreset::Brand);
}

/// A long translated page name (Catalan "Privadesa i emmagatzematge") stays
/// inside its nav item instead of running past the nav's edge.
#[gpui::test]
fn nav_labels_stay_inside_the_nav_in_a_long_locale(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| {
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("ca".parse().unwrap()),
        );
    });
    let (_view, vcx) = open(cx, &paths);
    for page in Page::ALL {
        let item: &'static str = Box::leak(format!("settings-nav-{}", page.id()).into_boxed_str());
        let label: &'static str =
            Box::leak(format!("settings-nav-{}-label", page.id()).into_boxed_str());
        let item_b = vcx
            .debug_bounds(item)
            .unwrap_or_else(|| panic!("{item} is drawn"));
        let label_b = vcx
            .debug_bounds(label)
            .unwrap_or_else(|| panic!("{label} is drawn"));
        assert!(
            label_b.right() <= item_b.right(),
            "{label} ends at {:?}, past its item at {:?}",
            label_b.right(),
            item_b.right()
        );
    }
}

#[gpui::test]
fn the_app_icon_choice_writes_its_setting(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Appearance);
    for (id, want) in [
        ("settings-app-icon-light", settings::AppIconStyle::Light),
        ("settings-app-icon-dark", settings::AppIconStyle::Dark),
        ("settings-app-icon-themed", settings::AppIconStyle::Themed),
        ("settings-app-icon-auto", settings::AppIconStyle::Auto),
    ] {
        click(vcx, id);
        assert_eq!(stored(&paths).app_icon, want, "{id}");
    }
}

fn min_size(vcx: &mut VisualTestContext) {
    vcx.simulate_resize(gpui::size(
        themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH,
        themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT,
    ));
    vcx.run_until_parked();
}

#[gpui::test]
fn keymap_page_keeps_search_and_context_whole_at_minimum_size(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    let (_view, vcx) = open_on(cx, &paths, Page::Keymap);
    vcx.simulate_resize(gpui::size(
        themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH,
        themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT,
    ));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("settings-keymap-col-context").is_some());
    min_size(vcx);
    let field = vcx
        .debug_bounds("settings-keymap-search")
        .expect("the search field");
    assert!(
        field.size.width >= themes::metrics::LAYOUT_SETTINGS_SEARCH_WIDTH,
        "{field:?}"
    );
    // No narrow Context column: the context sits whole under the action.
    assert!(vcx.debug_bounds("settings-keymap-col-context").is_none());
    assert!(vcx.debug_bounds("settings-keymap-context-under").is_some());
}

#[gpui::test]
fn workspace_names_stay_whole_at_minimum_size(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    cx.update(|cx| parla::settings_window::install(cx, std::sync::Arc::new(OneAccountHost)));
    let (_view, vcx) = open_on(cx, &paths, Page::Workspaces);
    min_size(vcx);
    let name = vcx
        .debug_bounds("settings-account-0-name")
        .expect("the workspace name");
    let out = vcx
        .debug_bounds("settings-account-0-signout")
        .expect("Sign out");
    // The buttons take their own line instead of squeezing the name.
    assert!(out.origin.y >= name.bottom(), "{name:?} {out:?}");
}

struct OneAccountHost;

impl parla::settings_window::SettingsHost for OneAccountHost {
    fn accounts(&self, _: &gpui::App) -> Vec<parla::settings_window::AccountRow> {
        use parla::settings_window::{AccountRow, AccountStatus, StoreStatus};
        vec![AccountRow {
            info: domain::AccountInfo {
                key: settings::WorkspaceKey::new("fake", "W1"),
                name: std::sync::Arc::from("Northwind Studio"),
                org: None,
                icon: None,
            },
            status: AccountStatus::Expired,
            user: None,
            store: StoreStatus::Open,
        }]
    }
}

#[derive(Default)]
struct RingHost(std::sync::Mutex<Vec<Option<String>>>);

impl parla::settings_window::SettingsHost for RingHost {
    fn play_ringtone(&self, _: &str, output: Option<&str>) -> Option<Box<dyn FnOnce()>> {
        self.0.lock().unwrap().push(output.map(str::to_owned));
        None
    }
}

#[gpui::test]
fn test_sound_plays_on_the_selected_speaker(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"calls":{"output_device":"Desk speaker"}}"#,
    )
    .unwrap();
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    let host = std::sync::Arc::new(RingHost::default());
    let installed = host.clone();
    cx.update(|cx| parla::settings_window::install(cx, installed));
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-test-sound");
    assert_eq!(
        *host.0.lock().unwrap(),
        vec![Some("Desk speaker".to_string())]
    );
}

#[gpui::test]
fn ringtone_preview_plays_on_the_selected_speaker(cx: &mut TestAppContext) {
    let (_dir, paths) = setup(cx);
    std::fs::write(
        &paths.settings,
        r#"{"calls":{"output_device":"Desk speaker"}}"#,
    )
    .unwrap();
    cx.update(|cx| {
        cx.global_mut::<SettingsStore>().reload();
    });
    let host = std::sync::Arc::new(RingHost::default());
    let installed = host.clone();
    cx.update(|cx| parla::settings_window::install(cx, installed));
    let (_view, vcx) = open_on(cx, &paths, Page::Calls);
    click(vcx, "settings-calls-ringtone-play-carillon");
    assert_eq!(
        *host.0.lock().unwrap(),
        vec![Some("Desk speaker".to_string())]
    );
}
