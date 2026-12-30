//! one golden image per component state, light and dark.

#[path = "../../media/tests/support/pdf_fixture.rs"]
mod pdf_fixture;

use gpui::{AnyElement, AppContext as _, IntoElement as _, ParentElement as _, Styled as _};
use themes::ActiveTheme as _;
use ui_testing::stage::{self, BannerFn, StageOptions};
use ui_testing::{Tolerance, UiHarness, Variant, assert_matches, scenario};

const SUITE: &str = "components";

fn run(name: &str, opts: impl Fn() -> StageOptions) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name(name).unwrap_or_else(|| panic!("no scenario {name}"));
        let img = stage::capture(&mut h, s, opts()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

fn plain(name: &str) {
    run(name, StageOptions::default);
}

fn session_expired() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        parla::expiry_banner::expiry_banner(cx, "Example Workspace", true, |_, _| {})
            .into_any_element()
    })
}

fn session_expired_uncached() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        parla::expiry_banner::expiry_banner(cx, "Example Workspace", false, |_, _| {})
            .into_any_element()
    })
}

fn start_failed() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        parla::root_view::start_failed_strip(
            cx,
            "network error: offline",
            Some(Box::new(|_, _| {})),
        )
        .into_any_element()
    })
}

fn session_expiring() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        parla::expiring_banner::expiring_banner(cx, "Example Workspace", |_, _| {})
            .into_any_element()
    })
}

fn offline() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        parla::offline_banner::offline_banner(cx, 2, |_, _| {}).into_any_element()
    })
}

fn config_error() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        let colors = *cx.theme().colors();
        parla::root_view::error_strip(
            &colors,
            themes::parla_tokens(cx.theme()).danger_soft,
            "settings.toml:3:5: expected a boolean",
        )
        .into_any_element()
    })
}

fn incoming_live_call() -> BannerFn {
    Box::new(|_, cx| -> AnyElement {
        let data = components::RingBannerData {
            caller: "Ada Lovelace".into(),
        };
        components::ring_banner(&data, |_, _, _| {}, |_, _, _| {}, cx).into_any_element()
    })
}

/// The update notice alone in a small window: the whole-window images would
/// not fit the baseline folder budget (40 MB per platform).
struct UpdateStrip {
    phase: parla::updates::UpdatePhase,
    can_install: bool,
    /// Why this build cannot update itself (the hint under the notice).
    unavailable: Option<parla::updates::self_update::Unavailable>,
}

impl UpdateStrip {
    fn notice(&self, cx: &mut gpui::App) -> parla::updates::UpdateNotice {
        let version = semver::Version::new(0, 6, 0);
        let url = url::Url::parse("https://github.com/oscarbc96/parla/releases/tag/v0.6.0")
            .expect("release url");
        let mut notice = parla::updates::notice_for(
            cx,
            &version,
            &url,
            self.phase,
            self.can_install,
            matches!(self.phase, parla::updates::UpdatePhase::Downloading { .. })
                .then_some((14_200_000, 21_800_000)),
        );
        notice.hint = self
            .unavailable
            .as_ref()
            .and_then(|reason| parla::updates::unavailable_hint(cx, reason));
        notice
    }
}

impl gpui::Render for UpdateStrip {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let notice = self.notice(cx);
        let ground = gpui::div()
            .relative()
            .size_full()
            .bg(cx.theme().colors().background);
        // An installed update is the board's card, the rest a persistent toast.
        if self.phase == parla::updates::UpdatePhase::Ready {
            return ground
                .p(themes::metrics::SPACE_1)
                .child(parla::update_banner::update_ready_card(cx, &notice))
                .into_any_element();
        }
        ground
            .child(components::Toasts::overlay(window, cx))
            .into_any_element()
    }
}

fn update_strip(name: &str, phase: parla::updates::UpdatePhase, can_install: bool) {
    update_strip_with(name, phase, can_install, None);
}

fn update_strip_with(
    name: &str,
    phase: parla::updates::UpdatePhase,
    can_install: bool,
    unavailable: Option<parla::updates::self_update::Unavailable>,
) {
    // The ready card and the toast are both floating panels.
    let (width, height) = if phase == parla::updates::UpdatePhase::Ready {
        (384.0, 156.0)
    } else if unavailable.is_some()
        || phase == parla::updates::UpdatePhase::Failed(parla::updates::UpdateFailure::NotAllowed)
    {
        // Two lines of text: the hint, or the App Management instructions.
        (420.0, 260.0)
    } else {
        (420.0, 200.0)
    };
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let unavailable = unavailable.clone();
        let w = h.open_sized(width, height, move |_, app| {
            app.new(|cx| {
                let strip = UpdateStrip {
                    phase,
                    can_install,
                    unavailable: unavailable.clone(),
                };
                if phase != parla::updates::UpdatePhase::Ready {
                    let notice = strip.notice(cx);
                    let mut banner = parla::toast::ConfigBanner::default();
                    banner.update = Some(notice);
                    cx.set_global(banner);
                    parla::update_toast::sync(cx);
                }
                strip
            })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn update_available() {
    update_strip(
        "update_available",
        parla::updates::UpdatePhase::Offer,
        false,
    );
}

#[test]
fn update_available_install() {
    update_strip(
        "update_available_install",
        parla::updates::UpdatePhase::Offer,
        true,
    );
}

#[test]
fn update_downloading() {
    update_strip(
        "update_downloading",
        parla::updates::UpdatePhase::Downloading { percent: 65 },
        true,
    );
}

#[test]
fn update_installing() {
    update_strip(
        "update_installing",
        parla::updates::UpdatePhase::Installing,
        true,
    );
}

#[test]
fn update_ready() {
    update_strip("update_ready", parla::updates::UpdatePhase::Ready, true);
}

#[test]
fn update_failed() {
    update_strip(
        "update_failed",
        parla::updates::UpdatePhase::Failed(parla::updates::UpdateFailure::Signature),
        true,
    );
}

/// macOS (App Management) refused the swap: the fix and Open System Settings.
#[test]
fn update_not_allowed() {
    update_strip(
        "update_not_allowed",
        parla::updates::UpdatePhase::Failed(parla::updates::UpdateFailure::NotAllowed),
        true,
    );
}

/// A read-only install offers Download only and says why.
#[test]
fn update_available_read_only() {
    update_strip_with(
        "update_available_read_only",
        parla::updates::UpdatePhase::Offer,
        false,
        Some(parla::updates::self_update::Unavailable::Bundle(
            parla::updates::install::NotInstallable::ReadOnly,
        )),
    );
}

/// The board's toast stack: a success with detail, View scheduled and Undo, a
/// link copy (link icon) and an error. The text comes from catalogs (the
/// components one and the fake one) so the pseudo-locale baseline exercises
/// every string.
fn toast_samples() -> StageOptions {
    StageOptions {
        toasts: Some(Box::new(|cx| {
            // The headless clock may run on while the frame settles: stay.
            let stay = std::time::Duration::from_secs(24 * 3600);
            let l = i18n::gpui::localizer(cx);
            let text = |ns: &str, id: &str| l.format(ns, id, None).into_owned();
            vec![
                components::Toast::new(
                    components::ToastKind::Success,
                    text("fake", "toast-sample-title"),
                )
                .detail(text("fake", "toast-sample-detail"))
                .action(text("fake", "toast-sample-view"), |_| {})
                .action(text("fake", "toast-sample-undo"), |_| {})
                .timeout(stay),
                components::Toast::new(
                    components::ToastKind::Info,
                    text("components", "toast-link-copied"),
                )
                .icon(components::IconName::Link)
                .timeout(stay),
                components::Toast::new(
                    components::ToastKind::Error,
                    text("fake", "toast-sample-error"),
                )
                .detail(text("fake", "toast-sample-error-detail"))
                .timeout(stay),
            ]
        })),
        ..Default::default()
    }
}

#[test]
fn toast_stack() {
    for v in Variant::defaults("toast_stack") {
        let mut h =
            UiHarness::with_catalogs(v, &[parla::catalog(), domain::test_support::fake_catalog()])
                .unwrap();
        let s = scenario::by_name("toast_stack").unwrap();
        let img = stage::capture(&mut h, s, toast_samples()).unwrap();
        assert_matches(SUITE, "toast_stack", &v, &img, Tolerance::default());
    }
}

/// A plugin's refused network call (board ErrorStates, "Plugin crashed,
/// permission denied"): the shield, what it tried and Review.
#[test]
fn plugin_denied_toast() {
    for v in Variant::defaults("plugin_denied_toast") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("plugin_denied_toast").unwrap();
        let opts = StageOptions {
            toasts: Some(Box::new(|cx| {
                vec![
                    parla::plugins::denied::toast("github", "network: api.example.com", cx)
                        // The headless clock may run on while the frame settles.
                        .timeout(std::time::Duration::from_secs(24 * 3600)),
                ]
            })),
            ..Default::default()
        };
        let img = stage::capture(&mut h, s, opts).unwrap();
        assert_matches(SUITE, "plugin_denied_toast", &v, &img, Tolerance::default());
    }
}

#[test]
fn toast_stack_en_xa() {
    for v in Variant::defaults("toast_stack_en_xa") {
        let mut h =
            UiHarness::with_catalogs(v, &[parla::catalog(), domain::test_support::fake_catalog()])
                .unwrap();
        h.app().update(|cx| {
            let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
            assert!(i18n::gpui::set_pref_with_os(
                cx,
                i18n::LocalePref::Code(xa),
                &[]
            ));
        });
        let s = scenario::by_name("toast_stack").unwrap();
        let img = stage::capture(&mut h, s, toast_samples()).unwrap();
        assert_matches(SUITE, "toast_stack_en_xa", &v, &img, Tolerance::default());
    }
}

/// The scenario in the `en-XA` pseudo-locale (text about 40% longer), to catch
/// clipped or overlapping text; its golden is named `<scenario>_en_xa`.
fn pseudo(name: &str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
            assert!(i18n::gpui::set_pref_with_os(
                cx,
                i18n::LocalePref::Code(xa),
                &[]
            ));
        });
        let s = scenario::by_name(name).unwrap_or_else(|| panic!("no scenario {name}"));
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        assert_matches(
            SUITE,
            &format!("{name}_en_xa"),
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The scenario in a shipped translation (`es`, `ca`), so each language has
/// a baseline to compare with the boards; its golden is `<scenario>_<code>`.
fn localized(name: &str, code: &str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let lang: i18n::LanguageIdentifier = code.parse().unwrap();
            assert!(i18n::gpui::set_pref_with_os(
                cx,
                i18n::LocalePref::Code(lang),
                &[]
            ));
        });
        let s = scenario::by_name(name).unwrap_or_else(|| panic!("no scenario {name}"));
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        assert_matches(
            SUITE,
            &format!("{name}_{code}"),
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn rail_and_header_es() {
    localized("rail_and_header", "es");
}

#[test]
fn rail_and_header_ca() {
    localized("rail_and_header", "ca");
}

#[test]
fn sign_in_long_es() {
    localized("sign_in_long", "es");
}

#[test]
fn sign_in_long_ca() {
    localized("sign_in_long", "ca");
}

#[test]
fn timeline_unread_divider_es() {
    localized("timeline_unread_divider", "es");
}

#[test]
fn timeline_unread_divider_ca() {
    localized("timeline_unread_divider", "ca");
}

#[test]
fn channel_browser_es() {
    localized("channel_browser", "es");
}

#[test]
fn channel_browser_ca() {
    localized("channel_browser", "ca");
}

#[test]
fn status_dialog_es() {
    localized("status_dialog", "es");
}

#[test]
fn status_dialog_ca() {
    localized("status_dialog", "ca");
}

#[test]
fn scheduled_view_es() {
    localized("scheduled_view", "es");
}

#[test]
fn scheduled_view_ca() {
    localized("scheduled_view", "ca");
}

#[test]
fn sign_in_en_xa() {
    pseudo("sign_in_long");
}

#[test]
fn sign_in_other_host_en_xa() {
    pseudo("sign_in_other_host_long");
}

#[test]
fn sign_in_form_en_xa() {
    pseudo("sign_in_form_long");
}

#[test]
fn workspace_picker_en_xa() {
    pseudo("workspace_picker");
}

/// The longest footer: Add takes a row of its own above the rest.
#[test]
fn workspace_picker_ca() {
    localized("workspace_picker", "ca");
}

#[test]
fn timeline_unread_divider_en_xa() {
    pseudo("timeline_unread_divider");
}

#[test]
fn rail_and_header_en_xa() {
    pseudo("rail_and_header");
}

#[test]
fn scheduled_long_en_xa() {
    pseudo("scheduled_long");
}

#[test]
fn channel_create_en_xa() {
    pseudo("channel_create");
}

#[test]
fn channel_browser_en_xa() {
    pseudo("channel_browser");
}

/// The scenario with the OS "Increase contrast" switch on: the brand themes
/// become Parla High Contrast Light and Dark. Golden `<scenario>_high_contrast`.
fn high_contrast(name: &str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let mut s = settings::Settings::default();
            s.theme.mode = match v.appearance {
                ui_testing::Appearance::Light => settings::ThemeMode::Light,
                ui_testing::Appearance::Dark => settings::ThemeMode::Dark,
            };
            themes::set_increase_contrast(cx, true);
            themes::apply(cx, &s);
            assert_eq!(cx.theme().kind(), themes::ThemeKind::HighContrast);
        });
        let s = scenario::by_name(name).unwrap_or_else(|| panic!("no scenario {name}"));
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        assert_matches(
            SUITE,
            &format!("{name}_high_contrast"),
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn timeline_rich_high_contrast() {
    high_contrast("timeline_rich");
}

/// The hover bar's "More actions" tooltip draws over the attachment under it
/// (PAR-163); `y` is the height of the button in the stage.
fn tooltip_over(name: &'static str, kind: &str, y: f32) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::tooltip_over(name, kind);
        let x = stage::TOOLTIP_STAGE_WIDTH - 37.0;
        let opts = StageOptions {
            tooltip_at: Some((x, y)),
            ..StageOptions::default()
        };
        let img = stage::capture(&mut h, s, opts).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// The pointer on a pull request card: beside its buttons the whole card
/// tints; on the ghost button that button still shows its own hover.
fn card_hover(name: &str, scenario: &str, at: (f32, f32)) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name(scenario).unwrap();
        let opts = StageOptions {
            pointer_at: Some(at),
            ..StageOptions::default()
        };
        let img = stage::capture(&mut h, s, opts).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// A drag over the text of a message: the selected ground runs under bold
/// text, inline code, a mention and a link, up to the middle of its last line.
#[test]
fn message_selection() {
    run("message_selection", || StageOptions {
        drag: Some(((400.0, 347.0), (445.0, 390.0))),
        ..StageOptions::default()
    });
}

/// A right-click on the link in the same message: its own Copy link and Open
/// link menu, not the message's actions.
#[test]
fn message_link_menu() {
    for v in Variant::defaults("message_link_menu") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("message_selection").unwrap();
        let opts = StageOptions {
            link_menu_at: Some((380.0, 370.0)),
            ..StageOptions::default()
        };
        let img = stage::capture(&mut h, s, opts).unwrap();
        assert_matches(SUITE, "message_link_menu", &v, &img, Tolerance::default());
    }
}

/// A right click on a link button: its menu copies the address and no more.
#[test]
fn app_control_link_menu() {
    for v in Variant::defaults("app_control_link_menu") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("app_controls_attachment").unwrap();
        let opts = StageOptions {
            link_menu_at: Some((636.0, 441.0)),
            ..StageOptions::default()
        };
        let img = stage::capture(&mut h, s, opts).unwrap();
        assert_matches(
            SUITE,
            "app_control_link_menu",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn plugin_link_preview_hover() {
    card_hover(
        "plugin_link_preview_card_hover",
        "plugin_link_preview_hover",
        (800.0, 430.0),
    );
}

#[test]
fn plugin_link_preview_button_hover() {
    card_hover(
        "plugin_link_preview_button_hover",
        "plugin_link_preview_hover",
        (540.0, 430.0),
    );
}

/// The pointer on a repository card tints the whole card, README included.
#[test]
fn plugin_link_preview_repo_hover() {
    card_hover(
        "plugin_link_preview_repo_card_hover",
        "plugin_link_preview_repo",
        (800.0, 430.0),
    );
}

#[test]
fn tooltip_over_audio() {
    tooltip_over("tooltip_over_audio", "audio", 352.0);
}

#[test]
fn tooltip_over_video() {
    tooltip_over("tooltip_over_video", "video", 174.0);
}

#[test]
fn tooltip_over_image() {
    tooltip_over("tooltip_over_image", "image", 386.0);
}

#[test]
fn tooltip_over_file() {
    tooltip_over("tooltip_over_file", "file", 386.0);
}

macro_rules! plain_tests {
    ($($name:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            plain(stringify!($name));
        }
    )*};
}

plain_tests!(
    sign_in,
    sign_in_form,
    sign_in_error,
    sign_in_waiting,
    sign_in_other_host,
    sign_in_other_host_long,
    sign_in_long,
    sign_in_form_long,
    workspace_picker,
    sidebar_busy,
    sidebar_width_default,
    sidebar_starred,
    sidebar_timed_mute,
    long_names,
    unresolved_names,
    rail_and_header,
    rail_self,
    rail_scroll,
    rail_multi,
    split_two,
    split_opening,
    split_thread,
    split_workspaces,
    split_zoomed,
    split_drop_target,
    rail_multi_window,
    rail_org,
    notify_controls,
    timeline_rich,
    app_controls,
    app_controls_emoji,
    app_controls_attachment,
    app_table_buttons,
    app_form,
    app_form_choices,
    app_form_blocked,
    timeline_unread_divider,
    timeline_date_menu,
    timeline_markup,
    timeline_bot_alert,
    timeline_code_links,
    timeline_app_card,
    timeline_report,
    timeline_charts,
    timeline_report_tiles,
    timeline_previews_collapsed,
    shared_channel,
    timeline_system_line,
    timeline_states,
    timeline_selected,
    timeline_enter_hint,
    timeline_hover_grouped,
    plugin_link_previews,
    plugin_link_preview_loading,
    plugin_link_preview_repo,
    plugin_link_preview_repo_expanded,
    plugin_linear_previews,
    plugin_linear_panel,
    plugin_linear_panel_confirm,
    jira_preview_cards,
    excalidraw_preview_cards,
    plugin_notion_previews,
    plugin_notion_panel,
    plugin_notion_panel_confirm,
    plugin_panel,
    plugin_panel_conversation,
    plugin_panel_markdown,
    plugin_panel_loading,
    plugin_panel_slow,
    plugin_panel_error,
    empty_conversation,
    timeline_loading,
    timeline_load_error,
    thread_loading,
    thread_load_error,
    dm_section_collapsed,
    dm_section_expanded,
    sidebar_pinned_scrolled,
    reactions,
    thread_open,
    thread_file_preview,
    thread_file_rows,
    thread_broadcast_channel,
    thread_broadcast_panel,
    thread_followed,
    composer_empty,
    composer_typing,
    composer_presend_check,
    composer_plugin_slash_note,
    composer_open_in_editor,
    gif_picker_results,
    gif_picker_loading,
    gif_picker_setup_card,
    gif_picker_install_card,
    gif_picker_empty,
    gif_picker_my_gifs,
    gif_picker_choose_folder,
    composer_multiline,
    composer_editing,
    composer_selection,
    composer_slash_menu,
    composer_slash_all,
    composer_slash_plugin,
    composer_slash_app,
    message_ephemeral_reply,
    composer_link_editor,
    composer_link_card,
    composer_emoji_button_picker,
    composer_custom_emoji,
    composer_live_formatting,
    composer_code_blocks,
    composer_code_language_search,
    composer_scrolled,
    composer_send_later_menu,
    composer_send_later_custom,
    scheduled_view,
    message_actions_menu,
    pins_popover,
    bookmarks_bar,
    bookmarks_bar_editing,
    later_view,
    later_view_in_progress,
    later_view_completed,
    threads_view,
    reminders_view,
    reminders_empty,
    reminder_edit,
    reminder_snooze_menu,
    drafts_view,
    drafts_empty,
    sidebar_sections_collapsed,
    sidebar_custom_sections,
    sidebar_organise,
    sidebar_organise_short,
    sidebar_section_menu,
    sidebar_settings_popover,
    scheduled_edit,
    scheduled_edit_time,
    profile_panel,
    profile_panel_photo_wide,
    profile_panel_photo_tall,
    profile_panel_photo_wide_fit,
    profile_panel_photo_tall_fit,
    profile_panel_photo_wide_actual,
    profile_panel_photo_tall_actual,
    profile_panel_photo_menu,
    profile_panel_own_photo_menu,
    profile_load_error,
    people_directory,
    people_directory_empty_search,
    people_directory_groups,
    group_panel,
    group_panel_loading,
    channel_details_about,
    channel_details_members,
    channel_details_recent,
    channel_details_show_all,
    presence_dots,
    live_call_awareness,
    live_call_self_in,
    live_call_card_in_call,
    live_call_web_meeting,
    live_call_web_audience,
    live_call_web_on_stage,
    webinar_hand_raised,
    webinar_attendees_empty,
    webinar_attendees,
    call_pill,
    call_pill_open,
    call_pill_connecting,
    call_pill_devices,
    call_pill_devices_short,
    call_pill_lost,
    call_pill_narrow,
    call_pill_narrow_960,
    live_call_start,
    status_dialog,
    status_dialog_custom,
    profile_editor,
    channel_create,
    channel_create_error,
    channel_browser,
    channel_edit,
    channel_invite,
    new_message_group,
    group_add_people,
    app_control_confirm,
    channel_leave_confirm,
    channel_archive_confirm,
    workspace_remove_confirm,
    delete_all_confirm,
    channel_browser_loading,
    channel_browser_filtered,
    channel_browser_archived,
    channel_browser_empty,
    channel_browser_error,
    channel_details_about_admin,
    channel_details_settings_admin,
    channel_details_member_menu,
    channel_details_member_menu_remove,
    status_presets,
    dm_header,
    dm_intro,
    dm_group_intro,
    all_unreads,
    all_mentions,
    all_scheduled,
    all_unreads_confirm,
    all_unreads_previews,
    all_unreads_later,
    all_unreads_narrow,
    all_activity,
    composer_mention_picker,
    composer_mention_groups,
    composer_channel_picker,
    composer_emoji_picker,
    emoji_picker_custom,
    composer_composing,
    composer_attachments,
    composer_record_button,
    composer_clip_recorder,
    composer_clip_review,
    composer_clip_denied,
    composer_clip_recorder_kinds,
    composer_clip_denied_screen,
    composer_snippet_offer,
    composer_snippet_languages,
    snippet_card,
    snippet_card_expanded,
    snippet_card_copied,
    snippet_diff,
    code_file_card,
    timeline_attachment_strip,
    timeline_file_previews,
    clip_controls,
    clip_speed_menu,
    audio_clip,
    audio_clip_open,
    audio_clip_menu,
    video_upload,
    files,
    files_tab,
    files_tab_empty,
    canvas_tab,
    files_page,
    files_upload_progress,
    files_upload_failed,
    search_results,
    search_pills,
    search_date_menu,
    search_recent,
    search_offline,
    search_preview,
    search_sort_menu,
    search_sorted_oldest,
    search_more_error,
);

#[test]
fn call_window_screen() {
    run("call_window_screen", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_live_call() {
    run("call_window_live_call", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_ringing() {
    run("call_window_ringing", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_gestures() {
    run("call_window_gestures", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_avatars() {
    run("call_window_avatars", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_tall_1() {
    run("call_window_tall_1", || StageOptions {
        call_window: true,
        call_tall: true,
        ..Default::default()
    });
}

#[test]
fn call_window_tall_2() {
    run("call_window_tall_2", || StageOptions {
        call_window: true,
        call_tall: true,
        ..Default::default()
    });
}

#[test]
fn call_window_tall_3() {
    run("call_window_tall_3", || StageOptions {
        call_window: true,
        call_tall: true,
        ..Default::default()
    });
}

#[test]
fn call_window_speaker() {
    run("call_window_speaker", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_window_on_top() {
    run("call_window_on_top", || StageOptions {
        call_window: true,
        keep_on_top: true,
        ..Default::default()
    });
}

#[test]
fn call_window_chat() {
    run("call_window_chat", || StageOptions {
        call_window: true,
        call_chat: true,
        ..Default::default()
    });
}

#[test]
fn call_share_picker() {
    run("call_share_picker", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_share_picker_window() {
    run("call_share_picker_window", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

#[test]
fn call_share_picker_window_short() {
    run("call_share_picker_window_short", || StageOptions {
        call_window: true,
        call_min_size: true,
        ..Default::default()
    });
}

#[test]
fn call_share_picker_region() {
    run("call_share_picker_region", || StageOptions {
        call_window: true,
        ..Default::default()
    });
}

/// The search field stays in the middle of the window beside the call pill.
#[test]
fn titlebar_call_wide() {
    run("titlebar_call_wide", || StageOptions {
        title_bars: Some(gpui::px(ui_testing::stage::CALL_STAGE_WIDTH)),
        ..Default::default()
    });
}

#[test]
fn titlebar_call_narrow() {
    run("titlebar_call_narrow", || StageOptions {
        title_bars: Some(themes::metrics::LAYOUT_WINDOW_MIN_WIDTH),
        ..Default::default()
    });
}

#[test]
fn region_overlay_hint() {
    run("region_overlay_hint", || StageOptions {
        region_overlay: true,
        ..Default::default()
    });
}

#[test]
fn region_overlay_selection() {
    run("region_overlay_selection", || StageOptions {
        region_overlay: true,
        ..Default::default()
    });
}

#[test]
fn call_share_presenting() {
    run("call_share_presenting", || StageOptions {
        call_window: true,
        call_min_size: true,
        ..Default::default()
    });
}

#[test]
fn call_share_presenting_region() {
    run("call_share_presenting_region", || StageOptions {
        call_window: true,
        call_min_size: true,
        ..Default::default()
    });
}

#[test]
fn call_share_presenting_paused() {
    run("call_share_presenting_paused", || StageOptions {
        call_window: true,
        call_min_size: true,
        ..Default::default()
    });
}

#[test]
fn call_mini_window() {
    run("call_mini_window", || StageOptions {
        call_mini: true,
        ..Default::default()
    });
}

#[test]
fn timeline_offline() {
    run("timeline_offline", || StageOptions {
        banner: Some(offline()),
        banner_above_composer: true,
        ..Default::default()
    });
}

#[test]
fn composer_session_expired() {
    run("composer_session_expired", || StageOptions {
        banner: Some(session_expired()),
        ..Default::default()
    });
}

#[test]
fn banner_session_expired() {
    run("banner_session_expired", || StageOptions {
        banner: Some(session_expired()),
        ..Default::default()
    });
}

#[test]
fn banner_session_expired_uncached() {
    run("banner_session_expired_uncached", || StageOptions {
        banner: Some(session_expired_uncached()),
        ..Default::default()
    });
}

#[test]
fn banner_start_failed() {
    run("banner_start_failed", || StageOptions {
        banner: Some(start_failed()),
        ..Default::default()
    });
}

#[test]
fn banner_session_expiring() {
    run("banner_session_expiring", || StageOptions {
        banner: Some(session_expiring()),
        ..Default::default()
    });
}

#[test]
fn banner_incoming_live_call() {
    run("banner_incoming_live_call", || StageOptions {
        banner: Some(incoming_live_call()),
        ..Default::default()
    });
}

#[test]
fn banner_config_error() {
    run("banner_config_error", || StageOptions {
        banner: Some(config_error()),
        ..Default::default()
    });
}

#[test]
fn emoji_picker_open() {
    // Same data as `reactions`, with the picker open on the newest message.
    for v in Variant::defaults("emoji_picker_open") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("reactions").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                picker: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, "emoji_picker_open", &v, &img, Tolerance::default());
    }
}

#[test]
fn quick_switcher_open() {
    use components::{SwitchItem, SwitchTarget};
    use domain::test_support::cid;
    let item = |w: &str, c: &str, label: &str, unread: bool, mentions: u32| SwitchItem {
        workspace: settings::WorkspaceKey::new("fake", w),
        target: SwitchTarget::Conversation(cid(c)),
        label: label.to_string().into(),
        workspace_name: if w == "w1" {
            "Example Workspace"
        } else {
            "Side Project"
        }
        .into(),
        unread,
        mentions,
        joined: true,
        kind: components::SwitchKind::Channel,
        initials: Default::default(),
        avatar: None,
        presence: None,
        context: None,
        group: components::SwitchGroup::default(),
        meta: Default::default(),
        highlights: Vec::new(),
        keywords: Default::default(),
    };
    let items = || {
        vec![
            item("w1", "C1", "general", false, 0),
            item("w1", "C2", "design-reviews", true, 0),
            SwitchItem {
                kind: components::SwitchKind::Direct,
                initials: "AL".into(),
                presence: Some(true),
                context: Some("Product designer \u{b7} 14:10".into()),
                ..item("w1", "D1", "Ana Lopez", true, 2)
            },
            item("w2", "C1", "general", false, 0),
            item("w2", "C3", "generators", false, 0),
            // A public channel the user is not in, marked "Not joined".
            SwitchItem {
                joined: false,
                ..item("w1", "C4", "gen-ai-lab", false, 0)
            },
            // A thread and a file opened lately (the Recent group).
            SwitchItem {
                target: SwitchTarget::Thread(domain::test_support::mid("C2", "1.000000")),
                kind: components::SwitchKind::Thread,
                ..item(
                    "w1",
                    "C2",
                    "Thread in #design-reviews: accent presets",
                    false,
                    0,
                )
            },
            SwitchItem {
                target: SwitchTarget::File(domain::FileId("F1".into())),
                kind: components::SwitchKind::File,
                context: Some("PDF".into()),
                ..item("w1", "C2", "Design tokens v1.pdf", false, 0)
            },
        ]
    };
    switcher_test("quick_switcher_open", items, "e");
}

/// The Forward dialog open over `rail_multi`: a quoted message, a search and
/// a chosen conversation.
#[test]
fn forward_dialog_open() {
    use components::{SwitchGroup, SwitchItem, SwitchKind, SwitchTarget};
    use domain::test_support::cid;
    let item = |c: &str, label: &str, kind: SwitchKind| SwitchItem {
        workspace: settings::WorkspaceKey::new("fake", "w1"),
        target: SwitchTarget::Conversation(cid(c)),
        label: label.to_string().into(),
        workspace_name: Default::default(),
        unread: false,
        mentions: 0,
        joined: true,
        kind,
        initials: Default::default(),
        avatar: None,
        presence: None,
        context: None,
        group: SwitchGroup::default(),
        meta: Default::default(),
        highlights: Vec::new(),
        keywords: Default::default(),
    };
    for v in Variant::defaults("forward_dialog_open") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("rail_multi").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                forward: Some((
                    vec![
                        item("C1", "general", SwitchKind::Channel),
                        item("C2", "design-reviews", SwitchKind::Channel),
                        item("D1", "Ana Lopez", SwitchKind::Direct),
                    ],
                    components::ForwardQuote {
                        author: "Ana Lopez".into(),
                        time: "14:10".into(),
                        text: "The accent presets are ready for review.".into(),
                        is_file: false,
                    },
                    String::new(),
                    Some(1),
                )),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, "forward_dialog_open", &v, &img, Tolerance::default());
    }
}

/// A person the Forward dialog lists for a field the name does not say.
#[test]
fn forward_dialog_person_field() {
    use components::{SwitchGroup, SwitchItem, SwitchKind, SwitchTarget};
    use domain::test_support::cid;
    let item = |c: &str, label: &str, kind: SwitchKind, known: &str| SwitchItem {
        workspace: settings::WorkspaceKey::new("fake", "w1"),
        target: SwitchTarget::Conversation(cid(c)),
        label: label.to_string().into(),
        workspace_name: Default::default(),
        unread: false,
        mentions: 0,
        joined: true,
        kind,
        initials: Default::default(),
        avatar: None,
        presence: None,
        context: None,
        group: SwitchGroup::default(),
        meta: Default::default(),
        highlights: Vec::new(),
        keywords: known.to_string().into(),
    };
    for v in Variant::defaults("forward_dialog_person_field") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("rail_multi").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                forward: Some((
                    vec![
                        item(
                            "D1",
                            "ana",
                            SwitchKind::Direct,
                            "ana\nAna Example\naexample\nProduct designer\nu2\n",
                        ),
                        item(
                            "D2",
                            "Zoe",
                            SwitchKind::Direct,
                            "Zoe\nZoe Lin\nzoe\nExample team lead\nu3\n",
                        ),
                    ],
                    components::ForwardQuote {
                        author: "Ana Lopez".into(),
                        time: "14:10".into(),
                        text: "The accent presets are ready for review.".into(),
                        is_file: false,
                    },
                    "designer".into(),
                    Some(0),
                )),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(
            SUITE,
            "forward_dialog_person_field",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// A matched label longer than the switcher ends in an ellipsis with its
/// matches still marked, instead of clipping at the edge.
#[test]
fn quick_switcher_long_match() {
    use components::{SwitchItem, SwitchTarget};
    use domain::test_support::cid;
    let items = || {
        vec![SwitchItem {
            workspace: settings::WorkspaceKey::new("fake", "w1"),
            target: SwitchTarget::Conversation(cid("C1")),
            label: "design-reviews-for-the-quarterly-planning-of-the-accessibility-and-localisation-working-group"
                .into(),
            workspace_name: "Example Workspace".into(),
            unread: false,
            mentions: 0,
            joined: true,
            kind: components::SwitchKind::Channel,
            initials: Default::default(),
            avatar: None,
            presence: None,
            context: None,
            group: components::SwitchGroup::default(),
            meta: Default::default(),
            highlights: Vec::new(),
            keywords: Default::default(),
        }]
    };
    switcher_test("quick_switcher_long_match", items, "re");
}

/// People found by something else than the name shown: the row says what matched.
#[test]
fn quick_switcher_person_field() {
    use components::{SwitchItem, SwitchKind, SwitchTarget, destination_item};
    let person = |id: &str, label: &str, initials: &str, known: &str| SwitchItem {
        kind: SwitchKind::Person,
        initials: initials.to_string().into(),
        keywords: format!("{label}\n{known}\n{id}").into(),
        ..destination_item(
            settings::WorkspaceKey::new("fake", "w1"),
            Default::default(),
            SwitchTarget::Person(domain::test_support::uid(id)),
            label.to_string(),
            components::IconName::Search,
            Some("Product designer \u{b7} 14:10".into()),
            "",
        )
    };
    let items = || {
        vec![
            person("u2", "ana", "A", "Ana Example\naexample\nProduct designer"),
            person("u3", "Zoe", "Z", "Zoe Lin\nzoe\nExample team lead"),
        ]
    };
    switcher_test("quick_switcher_person_field", items, "example");
}

/// The quick switcher open over `rail_multi` with `items` and `query`.
fn switcher_test(name: &str, items: impl Fn() -> Vec<components::SwitchItem>, query: &str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("rail_multi").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                switcher: Some((items(), query.into())),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// A notification menu over a scenario at a point.
fn menu_test(name: &str, scenario_name: &str, kind: components::MenuKind, at: (f32, f32)) {
    menu_test_with(name, scenario_name, kind, at, false);
}

fn menu_test_with(
    name: &str,
    scenario_name: &str,
    kind: components::MenuKind,
    at: (f32, f32),
    levels: bool,
) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name(scenario_name).unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                menu: Some((kind.clone(), at)),
                menu_levels: levels,
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// The notification menu in the `en-XA` pseudo-locale: a long label ends in an
/// ellipsis inside its row. Golden: `notify_menu_open_en_xa`.
#[test]
fn notify_menu_open_en_xa() {
    for v in Variant::defaults("notify_menu_open_en_xa") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
            assert!(i18n::gpui::set_pref_with_os(
                cx,
                i18n::LocalePref::Code(xa),
                &[]
            ));
        });
        let s = scenario::by_name("notify_controls").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                menu: Some((
                    components::MenuKind::Conversation(domain::test_support::cid("C1")),
                    (500.0, 80.0),
                )),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(
            SUITE,
            "notify_menu_open_en_xa",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn pause_menu_open() {
    menu_test(
        "pause_menu_open",
        "rail_multi",
        components::MenuKind::Workspace,
        (60.0, 40.0),
    );
}

#[test]
fn pause_menu_paused() {
    menu_test(
        "pause_menu_paused",
        "notify_controls",
        components::MenuKind::Workspace,
        (60.0, 40.0),
    );
}

/// The notification levels of one conversation (the header bell's menu).
#[test]
fn notify_menu_open() {
    menu_test(
        "notify_menu_open",
        "notify_controls",
        components::MenuKind::Conversation(domain::test_support::cid("C1")),
        (700.0, 80.0),
    );
}

/// The same menu with thread replies off, sound off and a timed mute running.
#[test]
fn notify_menu_extras() {
    menu_test(
        "notify_menu_extras",
        "notify_menu_extras",
        components::MenuKind::Conversation(domain::test_support::cid("C1")),
        (700.0, 80.0),
    );
}

/// The Sound select open: its choices in a submenu beside the menu.
#[test]
fn notify_menu_sound_open() {
    for v in Variant::defaults("notify_menu_sound_open") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("notify_menu_sound_open").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                menu: Some((
                    components::MenuKind::Conversation(domain::test_support::cid("C1")),
                    (400.0, 80.0),
                )),
                menu_sound: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(
            SUITE,
            "notify_menu_sound_open",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// A sidebar row's right-click menu (the starred channel, so it offers Unstar).
#[test]
fn conversation_menu_open() {
    menu_test(
        "conversation_menu_open",
        "sidebar_starred",
        components::MenuKind::Row(domain::test_support::cid("C4")),
        (150.0, 120.0),
    );
}

/// The same menu with Notifications open: the levels in a second popover.
#[test]
fn conversation_menu_levels() {
    menu_test_with(
        "conversation_menu_levels",
        "sidebar_starred",
        components::MenuKind::Row(domain::test_support::cid("C4")),
        (150.0, 120.0),
        true,
    );
}

/// The row menu's "Move to": the sections in a second popover.
#[test]
fn conversation_menu_move() {
    for v in Variant::defaults("conversation_menu_move") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("sidebar_starred").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                menu: Some((
                    components::MenuKind::Row(domain::test_support::cid("C4")),
                    (150.0, 120.0),
                )),
                menu_move: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(
            SUITE,
            "conversation_menu_move",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The header's title menu: the name and chevron pressed, the conversation's
/// actions under it. A channel (board ChannelMenus) and a direct message
/// (its subset: no Notifications row).
fn title_menu_test(name: &str, open: &str, at: (f32, f32)) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name(name).unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                menu: Some((
                    components::MenuKind::Row(domain::test_support::cid(open)),
                    at,
                )),
                title_menu: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn title_menu_channel() {
    title_menu_test("title_menu_channel", "C1", (348.0, 45.0));
}

#[test]
fn title_menu_dm() {
    title_menu_test("title_menu_dm", "D5", (388.0, 37.0));
}

/// The launch after a crash: the dialog over the window, previewing the
/// redacted report (board States). Light only: the baselines folder is
/// capped at 40 MB.
#[test]
fn crash_dialog() {
    for v in Variant::defaults("crash_dialog")
        .into_iter()
        .filter(|v| v.appearance == ui_testing::Appearance::Light)
    {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        // A quiet window behind the dialog keeps the golden small.
        let s = scenario::by_name("empty_conversation").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                banner: Some(Box::new(|window, cx| -> AnyElement {
                    parla::crash_dialog::render(
                        Some(
                            "Parla 0.4.0 (macOS 15.2, aarch64)\n\
                             panic: index out of bounds: the len is … but the index is …\n\
                             at components::timeline::Timeline::render_row\n\
                             at gpui::elements::list::List::layout\n\
                             at gpui::window::Window::draw"
                                .into(),
                        ),
                        parla::crash_dialog::CrashActions {
                            open_folder: Box::new(|_, _| {}),
                            delete: Box::new(|_, _| {}),
                            keep: Box::new(|_, _| {}),
                        },
                        window,
                        cx,
                    )
                })),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(SUITE, "crash_dialog", &v, &img, Tolerance::default());
    }
}

/// The launch after Parla closed while loading a plugin: the notice over
/// its scrim, in a window just big enough for it.
struct PluginOff;

impl gpui::Render for PluginOff {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .bg(cx.theme().colors().background)
            .child(parla::plugins::safe_mode::render(
                "Standup notes",
                parla::plugins::safe_mode::NoticeActions {
                    turn_on: Box::new(|_, _| {}),
                    open_settings: Box::new(|_, _| {}),
                    close: Box::new(|_, _| {}),
                },
                window,
                cx,
            ))
    }
}

#[test]
fn plugin_turned_off_notice() {
    for v in Variant::defaults("plugin_turned_off_notice") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(600.0, 300.0, |_, app| app.new(|_| PluginOff));
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "plugin_turned_off_notice",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The "running without the cache" strip alone, strip-sized (board States).
struct StoreStrip;

impl gpui::Render for StoreStrip {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .bg(cx.theme().colors().background)
            .child(parla::store_banner::store_banner(
                cx,
                "Example Workspace",
                parla::session::StoreHealth::Unreadable,
                false,
                |_, _, _| {},
            ))
    }
}

#[test]
fn store_banner_unreadable() {
    for v in Variant::defaults("store_banner_unreadable") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(960.0, 84.0, |_, app| app.new(|_| StoreStrip));
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "store_banner_unreadable",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The status dialog alone in a tall window, so its "Pause notifications"
/// choice (below the fold in the main window) shows: 1 hour, paused until
/// the status clears.
struct StatusPause {
    dialog: gpui::Entity<components::StatusDialog>,
}

impl gpui::Render for StatusPause {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .bg(cx.theme().colors().background)
            .p(themes::metrics::SPACE_6)
            .child(self.dialog.clone())
    }
}

#[test]
fn status_dialog_pause() {
    for v in Variant::defaults("status_dialog_pause") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(540.0, 900.0, |_, app| {
            let dialog = app.new(|cx| {
                let mut d = components::StatusDialog::new(None, cx)
                    .with_workspace("Example Workspace")
                    .with_pause(true);
                d.set_text("Focusing", cx);
                d.choose(components::ExpiryChoice::Minutes(60), cx);
                d.set_pause(true, cx);
                d
            });
            app.new(|_| StatusPause { dialog })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "status_dialog_pause", &v, &img, Tolerance::default());
    }
}

/// The main pane before a conversation is open: "You're all set" (board
/// Onboarding), pane-sized.
struct WelcomePane;

impl gpui::Render for WelcomePane {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .bg(cx.theme().colors().background)
            .child(components::onboarding::welcome_pane(
                "Example Workspace",
                12,
                4,
                cx,
            ))
    }
}

#[test]
fn welcome_pane() {
    for v in Variant::defaults("welcome_pane") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(720.0, 360.0, |_, app| app.new(|_| WelcomePane));
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "welcome_pane", &v, &img, Tolerance::default());
    }
}

#[test]
fn every_scenario_has_a_test() {
    let src = include_str!("visual_components.rs");
    for s in scenario::all() {
        assert!(
            src.contains(&format!("fn {}", s.name)) || src.contains(&format!("    {},", s.name)),
            "scenario {} has no visual test",
            s.name
        );
    }
}

/// The timeline and composer sit on the app ground (`bg.app`), apart from the
/// header and tabs' surface (the Main board).
#[test]
fn timeline_and_composer_use_the_app_background() {
    for v in Variant::defaults("long_names") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("long_names").unwrap();
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        let app = h.app().update(|cx| cx.theme().colors().background);
        let c = themes::color::hsla_to_rgba(app);
        let want = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        // Logical points: blank timeline area, and the composer's right padding.
        for (name, x, y) in [("timeline", 600.0, 75.0), ("composer", 954.0, 546.0)] {
            let p = img.get_pixel((x * v.scale) as u32, (y * v.scale) as u32).0;
            assert_eq!([p[0], p[1], p[2]], want, "{name} background in {v:?}");
        }
    }
}

/// An unbroken token wraps inside the column instead of running off the edge.
#[test]
fn long_unbroken_token_wraps_inside_the_column() {
    for v in Variant::defaults("long_names") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("long_names").unwrap();
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        let app = h.app().update(|cx| cx.theme().colors().background);
        let c = themes::color::hsla_to_rgba(app);
        let bg = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        // The message sits in the lower part of the timeline (logical 430..520).
        // Its right gutter (the last 12 points) must stay blank.
        let x0 = ((960.0 - 12.0) * v.scale) as u32;
        for y in (430.0 * v.scale) as u32..(520.0 * v.scale) as u32 {
            for x in x0..img.width() {
                let p = img.get_pixel(x, y).0;
                assert_eq!([p[0], p[1], p[2]], bg, "ink at ({x},{y}) in {v:?}");
            }
        }
    }
}

/// A clicked message is marked with the subtle `element.selected` surface, not
/// the saturated sidebar accent that drowned its text and metadata.
#[test]
fn selected_message_uses_the_subtle_selected_surface() {
    for v in Variant::defaults("timeline_selected") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("timeline_selected").unwrap();
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        let selected = h.app().update(|cx| cx.theme().colors().element_selected);
        let c = themes::color::hsla_to_rgba(selected);
        let want = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        // Logical point in the blank right part of the selected (middle) row.
        let p = img
            .get_pixel((940.0 * v.scale) as u32, (400.0 * v.scale) as u32)
            .0;
        assert_eq!([p[0], p[1], p[2]], want, "selected row background in {v:?}");
    }
}

/// The MCP write confirmation prompt, shown in a window-sized stage.
struct PromptStage(gpui::Entity<components::ConfirmWriteView>);

impl gpui::Render for PromptStage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        let bg = cx.theme().colors().background;
        div()
            .size_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    // The real prompt window (`write_confirm_window.rs`).
                    .w(
                        themes::metrics::LAYOUT_WINDOW_CONFIRM_MIN_WIDTH
                            + themes::metrics::SPACE_10,
                    )
                    .h(themes::metrics::LAYOUT_WINDOW_CONFIRM_HEIGHT)
                    .child(self.0.clone()),
            )
    }
}

/// The MCP write prompt for `client` (or for Ask, `in_app`).
fn confirm_write_capture(name: &str, client: &str, peer_pid: Option<u32>, in_app: bool) {
    use gpui::AppContext as _;
    use std::sync::Arc;
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let req = mcp::confirm::WriteRequest {
            client: mcp::audit::ClientInfo {
                id: mcp::limits::ClientId(1),
                name: Arc::from(client),
                key_name: Arc::from(client),
                peer_pid,
            },
            workspace: mcp::backend::WorkspaceInfo {
                key: settings::WorkspaceKey::new("fake", "W1"),
                name: Arc::from("Acme"),
                provider_display: Arc::from("Fakechat"),
                self_user: None,
                caps: domain::Capabilities::default(),
                signed_out: false,
            },
            as_user: Some(Arc::from("Marta Vidal")),
            in_app,
            action: mcp::confirm::WriteAction::Send {
                conversation_name: Arc::from("design-system"),
                thread: None,
                broadcast: false,
                text: Arc::from(
                    "Contrast check done: *muted* sidebar text passes AA.\n\
                     <@U1> stays literal, hidden \u{202e}override shows.",
                ),
            },
        };
        let w = h.open(move |_, cx| {
            let view = cx.new(|cx| components::ConfirmWriteView::new(req, cx));
            cx.new(|_| PromptStage(view))
        });
        // The prompt as the user meets it: window focused, buttons armed.
        h.app()
            .update_window(w.into(), |_, window, _| window.activate_window())
            .unwrap();
        h.settle();
        h.app().advance_clock(
            components::confirm_write::ARM_DELAY + std::time::Duration::from_millis(100),
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn confirm_write() {
    confirm_write_capture("confirm_write", "claude-code", Some(4242), false);
}

/// The same prompt for a write Ask asks for: "Ask (in Parla)", no
/// transport chip.
#[test]
fn confirm_write_ask() {
    confirm_write_capture("confirm_write_ask", "parla-ask", None, true);
}

/// The plugin install consent dialog over a dimmed Settings-sized window, as
/// `settings_window` hosts it (board PluginInstall).
struct InstallStage(gpui::Entity<components::plugin_install::PluginInstallDialog>);

impl gpui::Render for InstallStage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        let bg = cx.theme().colors().background;
        let overlay = themes::parla_tokens(cx.theme()).bg_overlay;
        div().size_full().bg(bg).child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .p(themes::metrics::SPACE_10)
                .bg(overlay)
                .child(self.0.clone()),
        )
    }
}

#[test]
fn plugin_install_giphy() {
    use gpui::AppContext as _;
    for v in Variant::defaults("plugin_install_giphy") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let mut consent =
            parla::plugins::consent::catalog_consent("giphy").expect("the catalog has GIPHY");
        // Each giphy release bumps its version; pin it so the baseline holds.
        let pinned = semver::Version::new(0, 1, 0);
        consent.toml = consent.toml.replacen(
            &format!("version = \"{}\"", consent.summary.version),
            &format!("version = \"{pinned}\""),
            1,
        );
        consent.summary.version = pinned;
        let w = h.open_sized(
            f32::from(themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH),
            f32::from(themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT),
            move |_, cx| {
                let l = i18n::gpui::localizer(cx);
                let info = parla::plugins::consent::install_info(&l, &consent);
                let dialog =
                    cx.new(|cx| components::plugin_install::PluginInstallDialog::new(info, cx));
                cx.new(|_| InstallStage(dialog))
            },
        );
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "plugin_install_giphy",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The install dialog for a package chosen with "Install from file…": the
/// "Unverified file" chip and every capability its manifest declares. A
/// window just wider than the dialog keeps the capture small.
#[test]
fn plugin_install_local_file() {
    use gpui::AppContext as _;
    const TOML: &str = r#"id = "standup-notes"
name = "Standup notes"
version = "0.3.1"
api = "0.2"
license = "MIT"
authors = ["Ada Example"]
activation = ["command:standup_notes::open"]

[capabilities]
network = ["api.example.com"]
storage = true

[[commands]]
id = "open"
title = "Open standup notes"
"#;
    for v in Variant::defaults("plugin_install_local_file") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let consent =
            parla::plugins::consent::file_consent(TOML).expect("the scenario manifest parses");
        let w = h.open_sized(
            f32::from(themes::metrics::LAYOUT_DIALOG_PLUGIN_INSTALL)
                + 2.0 * f32::from(themes::metrics::SPACE_10),
            f32::from(themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT),
            move |_, cx| {
                let l = i18n::gpui::localizer(cx);
                let info = parla::plugins::consent::install_info(&l, &consent);
                let dialog =
                    cx.new(|cx| components::plugin_install::PluginInstallDialog::new(info, cx));
                cx.new(|_| InstallStage(dialog))
            },
        );
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "plugin_install_local_file",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// A plugin's write prompt, captured armed, as the user meets it, after
/// `keys` (each re-arms the buttons once more).
fn plugin_prompt(name: &str, action: write_confirm::WriteAction, keys: &[&str]) {
    use gpui::AppContext as _;
    use std::sync::Arc;
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let req = write_confirm::WriteRequest::new(
            write_confirm::Requester::Plugin {
                id: Arc::from("standup-bot"),
                name: Arc::from("Standup Bot"),
                source: write_confirm::PluginSource::Registry,
            },
            write_confirm::Workspace {
                key: settings::WorkspaceKey::new("fake", "W1"),
                name: Arc::from("Acme"),
            },
            Some(Arc::from("Marta Vidal")),
            action.clone(),
        );
        let w = h.open(move |_, cx| {
            let view = cx.new(|cx| components::ConfirmWriteView::new(req, cx));
            cx.new(|_| PromptStage(view))
        });
        h.app()
            .update_window(w.into(), |_, window, _| window.activate_window())
            .unwrap();
        h.settle();
        h.app().advance_clock(
            components::confirm_write::ARM_DELAY + std::time::Duration::from_millis(100),
        );
        for key in keys {
            h.app()
                .update_window(w.into(), |_, window, cx| {
                    window.dispatch_keystroke(
                        gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap(),
                        cx,
                    );
                })
                .unwrap();
            h.settle();
            h.app().advance_clock(
                components::confirm_write::ARM_DELAY + std::time::Duration::from_millis(100),
            );
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn confirm_write_plugin_send() {
    plugin_prompt(
        "confirm_write_plugin_send",
        write_confirm::WriteAction::Send {
            conversation_name: std::sync::Arc::from("design-system"),
            thread: None,
            broadcast: false,
            text: std::sync::Arc::from("Standup in 5 minutes: post your update in the thread."),
        },
        &[],
    );
}

#[test]
fn confirm_write_plugin_delete() {
    plugin_prompt(
        "confirm_write_plugin_delete",
        write_confirm::WriteAction::Delete {
            conversation_name: std::sync::Arc::from("design-system"),
            message_excerpt: std::sync::Arc::from("Standup moved to 10:30 today."),
        },
        &[],
    );
}

/// The check box ticked from the keyboard, with its focus ring.
#[test]
fn confirm_write_plugin_remember() {
    plugin_prompt(
        "confirm_write_plugin_remember",
        write_confirm::WriteAction::Send {
            conversation_name: std::sync::Arc::from("design-system"),
            thread: None,
            broadcast: false,
            text: std::sync::Arc::from("Standup in 5 minutes: post your update in the thread."),
        },
        &["shift-tab", "space"],
    );
}

/// A write with no text of its own, remembered for the plugin.
#[test]
fn confirm_write_plugin_mark_read() {
    plugin_prompt(
        "confirm_write_plugin_mark_read",
        write_confirm::WriteAction::MarkRead {
            conversation_name: std::sync::Arc::from("design-system"),
        },
        &[],
    );
}

/// A plugin's local command (a post through the user's own program): the
/// command without its text, and the text by itself.
#[test]
fn confirm_write_plugin_command() {
    use gpui::AppContext as _;
    use std::sync::Arc;
    for v in Variant::defaults("confirm_write_plugin_command") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let req = write_confirm::WriteRequest::command(
            write_confirm::Requester::Plugin {
                id: Arc::from("github"),
                name: Arc::from("GitHub"),
                source: write_confirm::PluginSource::Registry,
            },
            "gh",
            [
                "pr",
                "review",
                "385",
                "-R",
                "northwind/parla",
                "--request-changes",
                "--body=\u{2026}",
            ],
            Some("Please update the docs first.\nThe new tokens are not in the theme guide yet."),
        );
        let w = h.open(move |_, cx| {
            let view = cx.new(|cx| components::ConfirmWriteView::new(req, cx));
            cx.new(|_| PromptStage(view))
        });
        h.app()
            .update_window(w.into(), |_, window, _| window.activate_window())
            .unwrap();
        h.settle();
        h.app().advance_clock(
            components::confirm_write::ARM_DELAY + std::time::Duration::from_millis(100),
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "confirm_write_plugin_command",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// A plugin's window (API 0.2) at `width`: the pull-request Files tab with
/// the header actions and, when `menu`, the More menu open. Window chrome
/// and traffic lights as a window a plugin opened.
fn plugin_window_scenario(
    name: &str,
    tree: std::sync::Arc<client_plugin_view::ViewTree>,
    width: gpui::Pixels,
    menu: bool,
) {
    plugin_window_tab_scenario(name, tree, 3, width, menu);
}

/// `plugin_window_scenario` with the tab shown chosen.
fn plugin_window_tab_scenario(
    name: &str,
    tree: std::sync::Arc<client_plugin_view::ViewTree>,
    tab: usize,
    width: gpui::Pixels,
    menu: bool,
) {
    use gpui::AppContext as _;
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let tree = tree.clone();
        let w = h.open_sized(
            width.into(),
            themes::metrics::LAYOUT_WINDOW_PLUGIN_HEIGHT.into(),
            move |_, app| {
                app.new(|cx| {
                    let mut panel = components::PluginPanel::new(
                        "pull-request".into(),
                        "GitHub".into(),
                        "Parla Light and Parla Dark as defaults".into(),
                        cx,
                    );
                    panel.set_tree(tree, cx);
                    panel.ui().select_tab("tabs", tab);
                    panel.set_window_chrome(
                        Some(components::plugin_panel::WindowChrome {
                            workspace: "Example Workspace".into(),
                            lights: true,
                        }),
                        cx,
                    );
                    if menu {
                        panel.show_header_menu(cx);
                    }
                    panel
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// The Files tab as a plugin window: unified diffs, file tree on the left.
#[test]
fn plugin_window_pr_files_unified() {
    plugin_window_scenario(
        "plugin_window_pr_files_unified",
        scenario::plugin_pr_files_tree(false, false),
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

/// The same with side-by-side diffs.
#[test]
fn plugin_window_pr_files_split() {
    plugin_window_scenario(
        "plugin_window_pr_files_split",
        scenario::plugin_pr_files_tree(true, false),
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

/// The file tree with its folders folded.
#[test]
fn plugin_window_pr_tree_collapsed() {
    plugin_window_scenario(
        "plugin_window_pr_tree_collapsed",
        scenario::plugin_pr_files_tree(false, true),
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

/// Narrower than `pane-stack`: the tree sits above the diffs.
#[test]
fn plugin_window_narrow_stacked() {
    plugin_window_scenario(
        "plugin_window_narrow_stacked",
        scenario::plugin_pr_files_tree(false, false),
        themes::metrics::LAYOUT_PANE_STACK - gpui::px(40.0),
        false,
    );
}

/// The header's More menu open over the Files tab.
#[test]
fn plugin_panel_header_menu_open() {
    plugin_window_scenario(
        "plugin_panel_header_menu_open",
        scenario::plugin_pr_files_tree(false, false),
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        true,
    );
}

/// The redesigned pull request window, one test per tab (Files, Commits,
/// Checks) and the Conversation tab with the More menu open.
#[test]
fn github_pr_window_files() {
    plugin_window_tab_scenario(
        "github_pr_window_files",
        scenario::github_pr_window_files_tree(),
        3,
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

#[test]
fn github_pr_window_conversation_menu_open() {
    plugin_window_tab_scenario(
        "github_pr_window_conversation_menu_open",
        scenario::github_pr_window_conversation_tree(),
        0,
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        true,
    );
}

#[test]
fn github_pr_window_commits() {
    plugin_window_tab_scenario(
        "github_pr_window_commits",
        scenario::github_pr_window_commits_tree(),
        1,
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

#[test]
fn github_pr_window_checks() {
    plugin_window_tab_scenario(
        "github_pr_window_checks",
        scenario::github_pr_window_checks_tree(),
        2,
        themes::metrics::LAYOUT_WINDOW_PLUGIN_WIDTH,
        false,
    );
}

/// The GitHub plugin's "New issue" panel, at the width of a side panel:
/// the form "Create issue from message" opens, filled in from the message.
#[test]
fn plugin_panel_issue() {
    use gpui::AppContext as _;
    for v in Variant::defaults("plugin_panel_issue") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::layout_detail_panel().into(),
            themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT.into(),
            move |_, app| {
                app.new(|cx| {
                    let mut panel = components::PluginPanel::new(
                        "github:1".into(),
                        "GitHub".into(),
                        "New issue".into(),
                        cx,
                    );
                    panel.set_tree(scenario::plugin_issue_form_tree(), cx);
                    panel
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "plugin_panel_issue", &v, &img, Tolerance::default());
    }
}

/// A Jira plugin panel at the width of a side panel, drawn from `tree`.
fn jira_panel_scenario(
    name: &str,
    title: &'static str,
    tree: fn() -> std::sync::Arc<client_plugin_view::ViewTree>,
) {
    use gpui::AppContext as _;
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::layout_detail_panel().into(),
            themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT.into(),
            move |_, app| {
                app.new(|cx| {
                    let mut panel = components::PluginPanel::new(
                        "jira:1".into(),
                        "Jira".into(),
                        title.into(),
                        cx,
                    );
                    panel.set_tree(tree(), cx);
                    panel
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// The Jira issue panel: the issue in full, the move picker and the comment
/// form with a draft.
#[test]
fn jira_issue_panel() {
    jira_panel_scenario(
        "jira_issue_panel",
        "PLAT-214",
        scenario::jira_issue_panel_tree,
    );
}

/// The Jira "New Jira issue" panel at its confirmation step.
#[test]
fn jira_create_confirm() {
    jira_panel_scenario(
        "jira_create_confirm",
        "New Jira issue",
        scenario::jira_create_confirm_tree,
    );
}

/// Names for the audit log stage.
struct StageNames;

impl components::AuditNames for StageNames {
    fn workspaces(&self, _: &gpui::App) -> Vec<(settings::WorkspaceKey, gpui::SharedString)> {
        vec![(settings::WorkspaceKey::new("fake", "W1"), "Acme".into())]
    }
    fn tools(&self) -> Vec<gpui::SharedString> {
        vec!["get_unreads".into(), "send_message".into()]
    }
    fn conversation(
        &self,
        _: &settings::WorkspaceKey,
        id: &str,
        _: &gpui::App,
    ) -> Option<gpui::SharedString> {
        (id == "C1").then(|| "general".into())
    }
}

#[test]
fn audit_log() {
    use gpui::AppContext as _;
    use std::sync::Arc;
    use store::{AppStore as _, AuditEntry, AuditOutcome, MemoryAppStore, WriteDecision};
    for v in Variant::defaults("audit_log") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let store = Arc::new(MemoryAppStore::default());
        let base = scenario::NOW_SECS as i64 * 1000;
        let rows = [
            (
                "get_unreads",
                Some("W1"),
                None,
                AuditOutcome::Ok,
                None,
                8,
                None,
            ),
            (
                "send_message",
                Some("W1"),
                Some("C1"),
                AuditOutcome::Ok,
                Some(WriteDecision::Confirmed),
                1450,
                Some("Deploy finished"),
            ),
            (
                "send_message",
                Some("W1"),
                Some("C1"),
                AuditOutcome::Declined,
                Some(WriteDecision::Declined),
                9200,
                None,
            ),
            (
                "search_messages",
                Some("W9"),
                None,
                AuditOutcome::Denied,
                None,
                1,
                None,
            ),
            (
                "get_unreads",
                None,
                None,
                AuditOutcome::RateLimited,
                None,
                0,
                None,
            ),
        ];
        for (i, (tool, ws, target, outcome, decision, ms, content)) in rows.into_iter().enumerate()
        {
            futures::executor::block_on(store.audit_append(AuditEntry {
                at_ms: base - (rows_len() - i as i64) * 61_000,
                client: Arc::from("claude-code"),
                peer_pid: Some(4242),
                tool: Arc::from(tool),
                workspace: ws.map(|w| settings::WorkspaceKey::new("fake", w)),
                target: target.map(Arc::from),
                outcome,
                detail: None,
                decision,
                duration_ms: ms,
                content: content.map(Arc::from),
            }))
            .unwrap();
        }
        let s: Arc<dyn store::AppStore> = store;
        let w = h.open(move |_, cx| {
            cx.new(|cx| components::AuditLogView::new(s, std::rc::Rc::new(StageNames), cx))
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "audit_log", &v, &img, Tolerance::default());
    }
}

fn rows_len() -> i64 {
    5
}

#[test]
fn command_palette_open() {
    use components::CommandItem;
    use gpui::SharedString;
    let items = || {
        vec![
            CommandItem {
                name: SharedString::from("workspace::QuickSwitch"),
                title: SharedString::from("Quick switch"),
                binding: Some(SharedString::from("cmd-k")),
            },
            CommandItem {
                name: SharedString::from("app::OpenSettings"),
                title: SharedString::from("Open settings"),
                binding: Some(SharedString::from("cmd-,")),
            },
            CommandItem {
                name: SharedString::from("theme::ToggleMode"),
                title: SharedString::from("Toggle light and dark mode"),
                binding: Some(SharedString::from("cmd-shift-l")),
            },
            CommandItem {
                name: SharedString::from("workspace::Search"),
                title: SharedString::from("Search"),
                binding: Some(SharedString::from("cmd-shift-f")),
            },
            CommandItem {
                name: SharedString::from("workspace::GoBack"),
                title: SharedString::from("Go back"),
                binding: Some(SharedString::from("cmd-[")),
            },
            CommandItem {
                name: SharedString::from("workspace::GoForward"),
                title: SharedString::from("Go forward"),
                binding: Some(SharedString::from("cmd-]")),
            },
            CommandItem {
                name: SharedString::from("store::RebuildCache"),
                title: SharedString::from("Rebuild cache"),
                binding: None,
            },
        ]
    };
    for v in Variant::defaults("command_palette_open") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("rail_multi").unwrap();
        let img = stage::capture(
            &mut h,
            s,
            StageOptions {
                command_palette: Some((items(), String::new())),
                ..Default::default()
            },
        )
        .unwrap();
        assert_matches(
            SUITE,
            "command_palette_open",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// Every icon of the UI set in a grid, each at the default size in the theme's
/// muted text colour, on the app background.
struct IconsGallery;

impl gpui::Render for IconsGallery {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        use themes::metrics::{ICON_SIZE_LG, SPACE_6, SPACE_8};
        let colors = *cx.theme().colors();
        div()
            .size_full()
            .flex()
            .flex_wrap()
            .content_start()
            .gap(SPACE_8)
            .p(SPACE_8)
            .bg(colors.background)
            .children(components::IconName::ALL.iter().map(|&name| {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(ICON_SIZE_LG * 2.0)
                    .rounded(themes::metrics::radius_sm())
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface_background)
                    .p(SPACE_6)
                    .child(components::Icon::new(name).size(ICON_SIZE_LG))
            }))
    }
}

#[test]
fn icons_gallery() {
    for v in Variant::defaults("icons_gallery") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open(|_, app| app.new(|_| IconsGallery));
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "icons_gallery", &v, &img, Tolerance::default());
    }
}

/// The About window at its own size, with a fixed version and build so a
/// release or a commit does not move the golden.
#[test]
fn about_window() {
    for v in Variant::defaults("about_window") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_ABOUT_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_ABOUT_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::about::view_with_build(
                        Vec::new(),
                        "1.2.3",
                        "a69825f \u{b7} 2026-11-20 \u{b7} aarch64-apple-darwin",
                    )
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "about_window", &v, &img, Tolerance::default());
    }
}

/// The About window with its Copy button confirming ("Copied", a check).
#[test]
fn about_window_copied() {
    for v in Variant::defaults("about_window_copied") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_ABOUT_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_ABOUT_HEIGHT.into(),
            |_, app| {
                components::copy_feedback::mark_copied("about-copy", app);
                app.new(|_| {
                    parla::about::view_with_build(
                        Vec::new(),
                        "1.2.3",
                        "a69825f \u{b7} 2026-11-20 \u{b7} aarch64-apple-darwin",
                    )
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "about_window_copied", &v, &img, Tolerance::default());
    }
}

/// The Settings window on the General page, at its own size, with a fixed
/// version and settings path so a release or a machine does not move the golden.
fn settings_general_capture(v: &Variant, name: &str, pseudo: bool) {
    settings_capture(v, name, pseudo, parla::settings_window::Page::General, None);
}

/// A settings file the Settings window reads through the store, for a page that
/// shows saved values (the board's keywords and quiet hours).
const SETTINGS_SEED_NOTIFICATIONS: &str = r#"{
  "notifications": {
    "desktop": "mentions",
    "keywords": ["release", "tokens", "design review", "on-call"],
    "quiet_hours": { "from": "20:00", "to": "08:00" }
  }
}"#;

fn settings_capture(
    v: &Variant,
    name: &str,
    pseudo: bool,
    page: parla::settings_window::Page,
    seed: Option<&str>,
) {
    settings_capture_with(v, name, pseudo, page, seed, |_| {});
}

/// [`settings_capture`] after `setup` ran on the app (a page that lists
/// workspaces installs a manager).
fn settings_capture_with(
    v: &Variant,
    name: &str,
    pseudo: bool,
    page: parla::settings_window::Page,
    seed: Option<&str>,
    setup: impl FnOnce(&mut gpui::App),
) {
    settings_capture_sized(v, name, pseudo, pseudo, page, seed, setup);
}

/// [`settings_capture_with`] with the window size chosen apart from the
/// locale: `min_size` renders at the window's minimum size.
fn settings_capture_sized(
    v: &Variant,
    name: &str,
    pseudo: bool,
    min_size: bool,
    page: parla::settings_window::Page,
    seed: Option<&str>,
    setup: impl FnOnce(&mut gpui::App),
) {
    settings_capture_then(v, name, pseudo, min_size, page, seed, setup, |_, _, _| {});
}

/// [`settings_capture_sized`], then `then` runs on the open page (a press
/// that opens a dialog) before the capture.
#[allow(clippy::too_many_arguments)]
fn settings_capture_then(
    v: &Variant,
    name: &str,
    pseudo: bool,
    min_size: bool,
    page: parla::settings_window::Page,
    seed: Option<&str>,
    setup: impl FnOnce(&mut gpui::App),
    then: impl FnOnce(
        &mut parla::settings_window::SettingsView,
        &mut gpui::Window,
        &mut gpui::Context<parla::settings_window::SettingsView>,
    ),
) {
    // The pseudo-locale golden uses the window's minimum size: it is the case
    // that clips, and it keeps the PNG under the 200 KB baseline limit. So do
    // pages dense enough to pass that limit at the default size.
    let (width, height) = if min_size {
        (
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH,
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT,
        )
    } else {
        (
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH,
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT,
        )
    };
    let mut h = UiHarness::with_catalogs(*v, &[parla::catalog()]).unwrap();
    if pseudo {
        h.app().update(|cx| {
            let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
            assert!(i18n::gpui::set_pref_with_os(
                cx,
                i18n::LocalePref::Code(xa),
                &[]
            ));
        });
    }
    h.app().update(setup);
    // A scenario that pins every value it shows needs no settings file at all.
    let _dir = seed.map(|text| {
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(&paths.settings, text).unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        dir
    });
    let w = h.open_sized(width.into(), height.into(), move |_, app| {
        app.new(|_| {
            parla::settings_window::view_on(
                std::path::PathBuf::from("/example/parla/settings.json"),
                "0.4.0".into(),
                page,
            )
        })
    });
    h.settle();
    h.app().update(|cx| w.update(cx, then)).unwrap();
    let img = h.capture(w.into()).unwrap();
    assert_matches(SUITE, name, v, &img, Tolerance::default());
}

/// Draws every packaged plugin at one fixed version, so a plugin release
/// (which bumps its manifest) changes no golden.
fn pin_packaged_plugin_version(cx: &mut gpui::App) {
    cx.set_global(parla::settings_window::PinnedPackagedVersion(
        "0.0.9".parse().unwrap(),
    ));
}

/// The Plugins page before install: `gh` is detected on the login PATH, no
/// user override is set, so Install is enabled and the permission card is
/// shown. The card state is pinned in a global: no real PATH or file decides
/// what the golden shows.
#[test]
fn settings_github_previewer() {
    for v in Variant::defaults("settings_github_previewer") {
        // Over the 200 KB baseline limit at the default size.
        settings_capture_sized(
            &v,
            "settings_github_previewer",
            false,
            true,
            parla::settings_window::Page::Plugins,
            None,
            |cx| {
                cx.set_global(parla::settings_window::GithubExecState {
                    detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                    user_path: String::new(),
                    path_problem: None,
                    installed: false,
                    enabled: false,
                });
            },
        );
    }
}

/// Settings › Plugins scrolled to the GitHub plugin's path field and
/// status line, with the card's `gh` facts pinned to `state`.
fn github_card_scrolled(name: &str, state: parla::settings_window::GithubExecState) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let state = state.clone();
        h.app().update(|cx| {
            cx.set_global(state);
            cx.set_global(parla::settings_window::PinnedCatalogPackaged);
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Plugins,
                    )
                })
            },
        );
        h.settle();
        h.app()
            .update_window(w.into(), |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.6, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_GH_PATH_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .unwrap();
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// How far the `gh` path scenarios scroll the Plugins page.
const SETTINGS_GH_PATH_SCROLL: f32 = 380.0;

/// The Plugins page when `gh` is not found: Install is disabled and the
/// status line says what to do (install it or give its path).
#[test]
fn settings_github_previewer_missing() {
    github_card_scrolled(
        "settings_github_previewer_missing",
        parla::settings_window::GithubExecState {
            detected: None,
            user_path: String::new(),
            path_problem: None,
            installed: false,
            enabled: false,
        },
    );
}

/// A saved `gh` path that cannot be used (here a relative one): the status
/// names the saved path and the reason shows under the field.
#[test]
fn settings_github_previewer_bad_path() {
    github_card_scrolled(
        "settings_github_previewer_bad_path",
        parla::settings_window::GithubExecState {
            detected: None,
            user_path: "gh".into(),
            path_problem: Some(parla::plugins::exec::ExecPathProblem::NotAbsolute),
            installed: false,
            enabled: false,
        },
    );
}

/// The installed card after the plugin went over its memory cap: the
/// stopped block with the reason and View log, Disable and Restart. Pinned,
/// so no plugin has to run out of memory.
#[test]
fn settings_github_previewer_stopped() {
    for v in Variant::defaults("settings_github_previewer_stopped") {
        settings_capture_sized(
            &v,
            "settings_github_previewer_stopped",
            false,
            true,
            parla::settings_window::Page::Plugins,
            None,
            |cx| {
                cx.set_global(parla::settings_window::GithubExecState {
                    detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                    user_path: String::new(),
                    path_problem: None,
                    installed: true,
                    enabled: true,
                });
                pin_packaged_plugin_version(cx);
                cx.set_global(parla::settings_window::PinnedPluginStops(vec![(
                    "github".into(),
                    parla::plugins::PluginStop {
                        reason: parla::plugins::FailureReason::MemoryLimit,
                        memory_mb: 16,
                        at: std::time::Instant::now(),
                    },
                )]));
            },
        );
    }
}

/// The GitHub card when the signed plugin index blocks the plugin: no
/// switch, the reason and an advisory link. Pinned, so no index is fetched.
#[test]
fn settings_github_previewer_blocked() {
    for v in Variant::defaults("settings_github_previewer_blocked") {
        settings_capture_sized(
            &v,
            "settings_github_previewer_blocked",
            false,
            true,
            parla::settings_window::Page::Plugins,
            None,
            |cx| {
                cx.set_global(parla::settings_window::GithubExecState {
                    detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                    user_path: String::new(),
                    path_problem: None,
                    installed: true,
                    enabled: true,
                });
                pin_packaged_plugin_version(cx);
                cx.set_global(parla::settings_window::PinnedPluginBlocks(vec![(
                    "github".into(),
                    parla::plugins::PluginBlock {
                        reason: "It sends repository names to a server it should not.".into(),
                        advisory: Some("https://example.org/advisory".into()),
                        malicious: false,
                    },
                )]));
            },
        );
    }
}

/// The same card after install: Uninstall, an enabled plugin, the user path in
/// the field and in the status line, and the three settings at their manifest
/// defaults. Pinned, so no package install, temp dir or real `gh` is involved.
#[test]
fn settings_github_previewer_installed() {
    for v in Variant::defaults("settings_github_previewer_installed") {
        // Over the 200 KB baseline limit at the default size.
        settings_capture_sized(
            &v,
            "settings_github_previewer_installed",
            false,
            true,
            parla::settings_window::Page::Plugins,
            None,
            |cx| {
                cx.set_global(parla::settings_window::GithubExecState {
                    detected: Some(std::path::PathBuf::from("/opt/tools/gh")),
                    user_path: "/opt/tools/gh".into(),
                    path_problem: None,
                    installed: true,
                    enabled: true,
                });
                pin_packaged_plugin_version(cx);
            },
        );
    }
}

/// The installed GitHub card on the beta channel, pinned to the installed
/// version: the Channel switch, the Version select and its Unpin button.
/// Synthetic data, the catalog and previewer state are pinned.
#[test]
fn settings_plugin_versions() {
    plugin_versions_capture("settings_plugin_versions", false);
}

/// [`settings_plugin_versions`] with the Version menu open. No signed index
/// is available to a visual scenario, so the menu lists the installed
/// version and the offline line.
#[test]
fn settings_plugin_versions_menu() {
    plugin_versions_capture("settings_plugin_versions_menu", true);
}

/// The open Version menu with a pinned version list: the latest beta, the
/// installed version and an older one, with their marks.
#[test]
fn settings_plugin_versions_menu_versions() {
    plugin_versions_capture("settings_plugin_versions_menu_versions", true);
}

fn plugin_versions_capture(name: &str, open_menu: bool) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::settings_window::GithubExecState {
                detected: Some(std::path::PathBuf::from("/opt/tools/gh")),
                user_path: "/opt/tools/gh".into(),
                path_problem: None,
                installed: true,
                enabled: true,
            });
            pin_packaged_plugin_version(cx);
            cx.set_global(parla::settings_window::PinnedCatalogPackaged);
            if name.ends_with("_versions") {
                cx.set_global(parla::settings_window::PinnedPluginVersions(
                    ["0.1.0-beta.1", "0.0.9", "0.0.8"]
                        .map(|v| v.parse().unwrap())
                        .to_vec(),
                ));
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{"plugins": {"github": {"channel": "beta", "pin": "0.0.9"}}}"#,
        )
        .unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Plugins,
                    )
                })
            },
        );
        h.settle();
        // Down to the card's Channel and Version rows.
        h.app()
            .update_window(w.into(), |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.6, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_VERSIONS_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .unwrap();
        h.settle();
        if open_menu {
            h.app()
                .update_window(w.into(), |root, _, cx| {
                    let view = root
                        .downcast::<parla::settings_window::SettingsView>()
                        .unwrap();
                    view.update(cx, |v, cx| v.open_version_menu("github", cx));
                })
                .unwrap();
            h.settle();
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// How far [`settings_plugin_versions`] scrolls the Plugins page.
const SETTINGS_VERSIONS_SCROLL: f32 = 280.0;

/// Settings › Plugins scrolled to the GIF providers (board SettingsPlugins):
/// the installed GitHub plugin's version, the tab order with My GIFs and
/// its arrows, and the My GIFs folder. Every value is pinned: the previewer's
/// state, the catalog, and a folder path in the seeded settings (no folder
/// is read).
#[test]
fn settings_gif_tab_order() {
    for v in Variant::defaults("settings_gif_tab_order") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::settings_window::GithubExecState {
                detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                user_path: String::new(),
                path_problem: None,
                installed: true,
                enabled: true,
            });
            pin_packaged_plugin_version(cx);
            cx.set_global(parla::settings_window::PinnedCatalogPackaged);
        });
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{"gifs": {"providers": ["my-gifs", "giphy", "klipy"], "folder": "~/Pictures/GIFs"}}"#,
        )
        .unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Plugins,
                    )
                })
            },
        );
        h.settle();
        // Down to the GIF providers' tab order and folder.
        h.app()
            .update_window(w.into(), |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.6, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_GIF_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .unwrap();
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_gif_tab_order",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// How far [`settings_gif_tab_order`] scrolls the Plugins page.
const SETTINGS_GIF_SCROLL: f32 = 1990.0;

/// The plugin browser over Settings › Plugins on Discover (board
/// PluginRegistry): the category nav with counts, the search field and one
/// card per official plugin. The GitHub plugin is pinned as installed, so
/// the golden shows both Install and Installed.
#[test]
fn settings_plugin_browser() {
    for v in Variant::defaults("settings_plugin_browser") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::settings_window::GithubExecState {
                detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                user_path: String::new(),
                path_problem: None,
                installed: true,
                enabled: true,
            });
            pin_packaged_plugin_version(cx);
            // With or without the plugin index, the golden is the same
            // (the UI job fetches no index).
            cx.set_global(parla::settings_window::PinnedCatalogPackaged);
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Plugins,
                    )
                    .with_plugin_browser()
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_plugin_browser",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The plugin browser while GIPHY installs: its button spins (after the
/// delay, a frozen first frame) and the other Install buttons are disabled.
#[test]
fn settings_plugin_installing() {
    for v in Variant::defaults("settings_plugin_installing") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::settings_window::GithubExecState {
                detected: Some(std::path::PathBuf::from("/usr/local/bin/gh")),
                user_path: String::new(),
                path_problem: None,
                installed: true,
                enabled: true,
            });
            pin_packaged_plugin_version(cx);
            cx.set_global(parla::settings_window::PinnedCatalogPackaged);
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Plugins,
                    )
                    .with_plugin_browser()
                    .with_installing_plugin("giphy")
                })
            },
        );
        h.settle();
        h.advance_clock(
            themes::metrics::DURATION_SPINNER_DELAY + std::time::Duration::from_millis(1),
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_plugin_installing",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The Appearance page at the Settings window size (defaults: System mode,
/// Parla Light and Parla Dark cards, compact density).
#[test]
fn settings_appearance() {
    for v in Variant::defaults("settings_appearance") {
        settings_capture(
            &v,
            "settings_appearance",
            false,
            parla::settings_window::Page::Appearance,
            None,
        );
    }
}

/// How far the Appearance page scrolls to bring the "App icon" row into view.
const SETTINGS_APPEARANCE_APP_ICON_SCROLL: f32 = 400.0;

/// The Appearance page scrolled to the "App icon" row, with Light selected.
#[test]
fn settings_appearance_app_icon() {
    for v in Variant::defaults("settings_appearance_app_icon") {
        settings_capture_then(
            &v,
            "settings_appearance_app_icon",
            false,
            false,
            parla::settings_window::Page::Appearance,
            Some(r#"{ "app_icon": "light" }"#),
            |_| {},
            |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.6, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_APPEARANCE_APP_ICON_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            },
        );
    }
}

/// The Appearance page under "Increase contrast": the high contrast cards
/// are marked, the accent presets are disabled with their hint, and the
/// keyboard focus ring sits on the first control (one Tab).
#[test]
fn settings_appearance_high_contrast() {
    for v in Variant::defaults("settings_appearance_high_contrast") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let mut s = settings::Settings::default();
            s.theme.mode = match v.appearance {
                ui_testing::Appearance::Light => settings::ThemeMode::Light,
                ui_testing::Appearance::Dark => settings::ThemeMode::Dark,
            };
            themes::set_increase_contrast(cx, true);
            themes::apply(cx, &s);
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Appearance,
                    )
                })
            },
        );
        h.app()
            .update_window(w.into(), |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse("tab").unwrap(), cx);
            })
            .unwrap();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_appearance_high_contrast",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The Notifications page at the Settings window size, with keywords and
/// quiet hours set.
#[test]
fn settings_notifications() {
    for v in Variant::defaults("settings_notifications") {
        settings_capture(
            &v,
            "settings_notifications",
            false,
            parla::settings_window::Page::Notifications,
            Some(SETTINGS_SEED_NOTIFICATIONS),
        );
    }
}

/// The overrides table's rows, fixed (synthetic names); edits are dropped.
struct FixedOverrides(Vec<parla::settings_window::OverrideRow>);

impl parla::settings_window::OverridesSource for FixedOverrides {
    fn rows(&self, _: &gpui::App) -> Vec<parla::settings_window::OverrideRow> {
        self.0.clone()
    }
    fn set(
        &self,
        _: &parla::settings_window::OverrideRow,
        _: domain::ConversationPrefs,
        _: domain::NotifyExtras,
        _: &mut gpui::App,
    ) {
    }
}

/// Three overrides in two workspaces, as on the SettingsNotifications board.
fn sample_overrides() -> Vec<parla::settings_window::OverrideRow> {
    use domain::{ConversationKind as K, ConversationPrefs, NotifyExtras, NotifyLevel as L};
    let row = |ws: &str, ws_name: &str, id: &str, kind, name: &str, level, muted, sound_off| {
        parla::settings_window::OverrideRow {
            workspace: settings::WorkspaceKey::new("fake", ws),
            workspace_name: ws_name.to_string().into(),
            conversation: domain::ConversationId(id.into()),
            kind,
            name: name.to_string().into(),
            prefs: ConversationPrefs { level, muted },
            extras: NotifyExtras {
                sound_off,
                ..Default::default()
            },
        }
    };
    vec![
        row(
            "W1",
            "Northwind Studio",
            "C1",
            K::Channel,
            "eng-desktop",
            L::All,
            false,
            false,
        ),
        row(
            "W1",
            "Northwind Studio",
            "C2",
            K::Channel,
            "announcements",
            L::Default,
            true,
            true,
        ),
        row(
            "W2",
            "Fieldwork",
            "C3",
            K::PrivateChannel,
            "leadership",
            L::Mentions,
            false,
            false,
        ),
    ]
}

/// Settings › Notifications scrolled down to the sound tiles and the
/// per-conversation overrides (`rows`; none shows the empty state), with
/// the first row's Notify menu open when `menu`.
fn settings_overrides(name: &str, rows: Vec<parla::settings_window::OverrideRow>, menu: bool) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let rows = rows.clone();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Notifications,
                    )
                    .with_notify_overrides(std::rc::Rc::new(FixedOverrides(rows)))
                })
            },
        );
        h.settle();
        h.app()
            .update_window(w.into(), |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.6, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_OVERRIDES_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .unwrap();
        h.settle();
        if menu {
            h.app()
                .update(|cx| w.update(cx, |v, _, cx| v.open_override_notify_menu(0, cx)))
                .unwrap();
            h.settle();
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// How far the overrides scenarios scroll Notifications: from the sound tiles
/// to the end of the page.
const SETTINGS_OVERRIDES_SCROLL: f32 = 380.0;

/// The overrides table with three rows (the SettingsNotifications board).
#[test]
fn settings_notifications_overrides() {
    settings_overrides(
        "settings_notifications_overrides",
        sample_overrides(),
        false,
    );
}

/// No conversation has its own level or sound: the table's empty state.
#[test]
fn settings_notifications_overrides_empty() {
    settings_overrides("settings_notifications_overrides_empty", Vec::new(), false);
}

/// The first row's Notify pill open: the levels and Muted, floating.
#[test]
fn settings_notifications_override_menu() {
    settings_overrides(
        "settings_notifications_override_menu",
        sample_overrides(),
        true,
    );
}

/// The theme editor over Appearance (the ThemeEditor board): the Sidebar
/// group of a fork of the built-in theme with three tokens edited, so the
/// header shows Unsaved and the count, the rows their changed dots and the
/// preview and JSON the new colours.
#[test]
fn settings_theme_editor() {
    for v in Variant::defaults("settings_theme_editor") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Appearance,
                    )
                })
            },
        );
        let edits: [(&str, &str); 3] = match v.appearance {
            ui_testing::Appearance::Light => [
                ("parla.sidebar_background", "#2E2A66"),
                ("parla.sidebar_active", "#4F4C99"),
                ("parla.sidebar_text", "#E4E2F7"),
            ],
            ui_testing::Appearance::Dark => [
                ("parla.sidebar_background", "#1B1940"),
                ("parla.sidebar_active", "#3A3778"),
                ("parla.sidebar_text", "#C9C6EA"),
            ],
        };
        h.app()
            .update(|cx| {
                w.update(cx, |v, _, cx| {
                    v.open_theme_editor(cx);
                    v.theme_editor_select_group("sidebar", cx);
                    for (key, hex) in edits {
                        v.set_theme_editor_hex(key, hex, cx);
                    }
                })
            })
            .unwrap();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_theme_editor",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The editor's groups with state colour rows, each on a window tall enough to
/// list all of its rows.
fn theme_editor_group(name: &'static str, group: &'static str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let height: f32 = themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            height * 1.5,
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Appearance,
                    )
                })
            },
        );
        h.app()
            .update(|cx| {
                w.update(cx, |v, _, cx| {
                    v.open_theme_editor(cx);
                    v.theme_editor_select_group(group, cx);
                })
            })
            .unwrap();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn settings_theme_editor_surfaces() {
    theme_editor_group("settings_theme_editor_surfaces", "surfaces");
}

#[test]
fn settings_theme_editor_text() {
    theme_editor_group("settings_theme_editor_text", "text");
}

#[test]
fn settings_theme_editor_accent() {
    theme_editor_group("settings_theme_editor_accent", "accent");
}

#[test]
fn settings_theme_editor_status() {
    theme_editor_group("settings_theme_editor_status", "status");
}

/// The MCP page with the server on and one workspace shared with writes.
#[test]
fn settings_mcp() {
    for v in Variant::defaults("settings_mcp") {
        settings_capture_rows(
            &v,
            "settings_mcp",
            parla::settings_window::Page::Mcp,
            Some(
                r#"{ "mcp": { "enabled": true, "workspaces": {
                    "fake/W1": { "enabled": true, "allow_writes": true } } } }"#,
            ),
            sample_audit_rows(),
        );
    }
}

/// Three audit entries for the MCP page's table: a read, a confirmed write
/// and a declined one.
fn sample_audit_rows() -> Vec<store::AuditRow> {
    let row = |id: i64, at: i64, tool: &str, outcome: store::AuditOutcome| store::AuditRow {
        id,
        entry: store::AuditEntry {
            at_ms: at,
            client: "Claude Desktop".into(),
            peer_pid: None,
            tool: tool.into(),
            workspace: Some(settings::WorkspaceKey::new("fake", "W1")),
            target: None,
            outcome,
            detail: None,
            decision: None,
            duration_ms: 40,
            content: None,
        },
    };
    let t0 = 1_700_000_000_000;
    vec![
        row(
            3,
            t0 + 120_000,
            "send_message",
            store::AuditOutcome::Declined,
        ),
        row(2, t0 + 60_000, "send_message", store::AuditOutcome::Ok),
        row(1, t0, "search_messages", store::AuditOutcome::Ok),
    ]
}

/// [`settings_capture`] with the MCP page's audit rows given.
fn settings_capture_rows(
    v: &Variant,
    name: &str,
    page: parla::settings_window::Page,
    seed: Option<&str>,
    rows: Vec<store::AuditRow>,
) {
    let mut h = UiHarness::with_catalogs(*v, &[parla::catalog()]).unwrap();
    let _dir = seed.map(|text| {
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(&paths.settings, text).unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        dir
    });
    // Two agents found, nothing installed; only their names render.
    let home = tempfile::tempdir().unwrap();
    for agent in [".claude", ".codex"] {
        std::fs::create_dir(home.path().join(agent)).unwrap();
    }
    let skills = mcp::skill::SkillInstaller::new(home.path(), home.path().join("skills.json"));
    let w = h.open_sized(
        themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
        // Taller than the window, so all three sections of the page render.
        (themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT * 2.2).into(),
        move |_, app| {
            app.new(|_| {
                parla::settings_window::view_on(
                    std::path::PathBuf::from("/example/parla/settings.json"),
                    "0.4.0".into(),
                    page,
                )
                .with_recent_audit(rows)
                .with_cli_installer(mcp::cli_install::Installer::new(
                    "/example/Parla",
                    "/example/.local/bin/parla",
                ))
                .with_skill_installer(skills.clone())
            })
        },
    );
    let img = h.capture(w.into()).unwrap();
    assert_matches(SUITE, name, v, &img, Tolerance::default());
}

/// The Calls page with its defaults (ring on, Parla chime, Parla audio, muted).
#[test]
fn settings_calls() {
    for v in Variant::defaults("settings_calls") {
        settings_capture(
            &v,
            "settings_calls",
            false,
            parla::settings_window::Page::Calls,
            None,
        );
    }
}

/// The Calls page with the microphone select open: the list floats over the
/// Speaker row below it instead of pushing it down.
#[test]
fn settings_calls_select_open() {
    settings_calls_select(
        "settings_calls_select_open",
        vec!["Built-in Microphone".into(), "USB Microphone".into()],
    );
}

/// The microphone select with a long list: the search field on top, focused,
/// above the first rows.
#[test]
fn settings_calls_select_search() {
    let mut mics: Vec<String> = vec!["Built-in Microphone".into(), "USB Microphone".into()];
    mics.extend((1..=14).map(|i| format!("Studio Microphone {i}")));
    settings_calls_select("settings_calls_select_search", mics);
}

fn settings_calls_select(name: &str, mics: Vec<String>) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let mics = mics.clone();
        h.app().update(|cx| {
            parla::settings_window::install_host(cx);
            cx.set_global(parla::call_manager::DeviceLister(std::sync::Arc::new(
                move || (mics.clone(), vec!["Built-in Speakers".into()]),
            )))
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Calls,
                    )
                })
            },
        );
        h.app()
            .update(|cx| w.update(cx, |v, _, cx| v.open_input_select(cx)))
            .unwrap();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// One video picture in its window, placed by the function.
struct PictureView(components::VideoPicture, fn() -> gpui::ObjectFit);

impl gpui::Render for PictureView {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        self.0.clone().element(self.1())
    }
}

/// Video-range BT.601 bars with the RGB they stand for. Every path to the
/// screen (GPU surface on macOS, BGRA elsewhere) paints them the same.
#[test]
fn video_frames_are_painted_in_the_right_colours() {
    const BARS: [([u8; 3], [u8; 3]); 8] = [
        ([235, 128, 128], [255, 255, 255]),
        ([210, 16, 146], [255, 255, 0]),
        ([170, 166, 16], [0, 255, 255]),
        ([145, 54, 34], [0, 255, 0]),
        ([106, 202, 222], [255, 0, 255]),
        ([81, 90, 240], [255, 0, 0]),
        ([41, 240, 110], [0, 0, 255]),
        ([16, 128, 128], [0, 0, 0]),
    ];
    let (w, h) = (320usize, 64usize);
    let plane =
        |w: usize, h: usize, c: usize| (0..w * h).map(move |i| BARS[i % w * BARS.len() / w].0[c]);
    let data = plane(w, h, 0)
        .chain(plane(w / 2, h / 2, 1))
        .chain(plane(w / 2, h / 2, 2))
        .collect();
    let frame = calls::video::I420Frame::new(w as u32, h as u32, 0, data).unwrap();
    let painted = calls::video::Painter::default().picture(&frame);
    #[cfg(target_os = "macos")]
    assert!(matches!(
        painted.pixels,
        calls::frames::FramePixels::Surface(_)
    ));
    for (path, picture) in [("window", painted), ("CPU", frame.to_bgra().into())] {
        let picture = parla::settings_window::video_picture(picture).unwrap();
        let mut h = UiHarness::new(Variant::defaults("video-colours")[0].clone()).unwrap();
        let window = h.open_sized(320., 64., move |_, app| {
            app.new(|_| PictureView(picture, || gpui::ObjectFit::Contain))
        });
        let img = h.capture(window.into()).unwrap();
        for (i, (_, want)) in BARS.iter().enumerate() {
            let x = img.width() * (2 * i as u32 + 1) / (2 * BARS.len() as u32);
            let got = img.get_pixel(x, img.height() / 2).0;
            let off = got.iter().zip(want).map(|(g, w)| g.abs_diff(*w)).max();
            assert!(
                off <= Some(3),
                "{path}, bar {i}: got {got:?}, want {want:?}"
            );
        }
    }
}

/// [`bars_over_white`] as the GPU surface and as the image of the same frame.
#[cfg(target_os = "macos")]
fn surface_and_image(w: usize, h: usize) -> [components::VideoPicture; 2] {
    let frame = bars_over_white(w, h);
    let painted = calls::video::Painter::default().picture(&frame);
    assert!(matches!(
        painted.pixels,
        calls::frames::FramePixels::Surface(_)
    ));
    [painted, frame.to_bgra().into()].map(|f| parla::settings_window::video_picture(f).unwrap())
}

/// Eight colour bars over white, between a black stripe along the top and
/// one along the bottom.
#[cfg(target_os = "macos")]
fn bars_over_white(w: usize, h: usize) -> calls::video::I420Frame {
    let bars = |w: usize, h: usize, values: [u8; 8], white: u8, edge: u8| {
        (0..w * h).map(move |i| {
            let row = i / w;
            if row < h / 8 || row >= h - h / 8 {
                edge
            } else if row < h / 2 {
                values[i % w * 8 / w]
            } else {
                white
            }
        })
    };
    let data = bars(w, h, [210, 170, 145, 106, 81, 41, 120, 60], 235, 16)
        .chain(bars(
            w / 2,
            h / 2,
            [16, 166, 54, 202, 90, 240, 128, 128],
            128,
            128,
        ))
        .chain(bars(
            w / 2,
            h / 2,
            [146, 16, 34, 222, 240, 110, 128, 128],
            128,
            128,
        ))
        .collect();
    calls::video::I420Frame::new(w as u32, h as u32, 0, data).unwrap()
}

/// The call window's stage with somebody's shared screen.
#[cfg(target_os = "macos")]
struct SharedScreenView(components::VideoPicture, components::ScreenFit);

#[cfg(target_os = "macos")]
impl gpui::Render for SharedScreenView {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let model = components::VideoStageModel {
            screen: Some(components::VideoTileModel {
                id: "s".into(),
                name: "Screen".into(),
                speaking: false,
                own: false,
                muted: false,
                camera: true,
                avatar: None,
                face_name: None,
            }),
            fill: true,
            ..Default::default()
        };
        let viewer = components::ScreenViewer {
            fit: self.1,
            full_screen: Some(false),
            on: std::rc::Rc::new(|_, _, _| {}),
        };
        let picture = self.0.clone();
        components::video_stage_with(
            model.content(cx),
            move |_| Some(picture.clone()),
            window.viewport_size(),
            Some(viewer),
            cx,
        )
    }
}

/// The share of pixels that differ visibly.
#[cfg(target_os = "macos")]
fn differing(a: &image::RgbaImage, b: &image::RgbaImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    let far = |(a, b): (&image::Rgba<u8>, &image::Rgba<u8>)| {
        a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 12)
    };
    let count = a.pixels().zip(b.pixels()).filter(|p| far(*p)).count();
    count as f64 / f64::from(a.width() * a.height())
}

/// A shared screen the GPU paints sits where the image of the same frame
/// does, whole or at its own size. The image has visual baselines.
#[cfg(target_os = "macos")]
#[test]
fn a_shared_screen_surface_is_placed_like_its_image() {
    use components::ScreenFit::{Actual, Fit};
    // Narrower and wider than the view, and larger than it.
    for (w, h) in [(320, 400), (640, 160), (1280, 960)] {
        let mut whole = None;
        for fit in [Fit, Actual] {
            let [surface, image] = surface_and_image(w, h).map(|picture| {
                let mut h = UiHarness::new(Variant::defaults("video-screen")[0].clone()).unwrap();
                let window = h.open_sized(600., 400., move |_, app| {
                    app.new(|_| SharedScreenView(picture, fit))
                });
                h.capture(window.into()).unwrap()
            });
            let off = differing(&surface, &image);
            // The GPU blends the colours of two bars where they meet; the image
            // has a hard edge there. That is about 1 % of the window.
            assert!(off < 0.02, "{w}x{h} {fit:?}: {:.1} % differs", off * 100.0);
            if let Some(whole) = whole.replace(surface) {
                let moved = differing(&whole, &image);
                assert!(moved > 0.05, "{w}x{h}: both sizes look the same");
            }
        }
    }
}

/// A camera that does not have its tile's shape keeps its proportions, fills
/// the tile and shows its middle.
#[cfg(target_os = "macos")]
#[test]
fn a_camera_surface_fills_its_tile_from_the_middle() {
    for (w, h) in [(320, 240), (120, 240), (640, 160)] {
        let frame = bars_over_white(w, h);
        let bgra = calls::frames::VideoFrame::from(frame.to_bgra());
        let calls::frames::FramePixels::Bgra(bgra) = bgra.pixels else {
            panic!("packed pixels");
        };
        let source = |x: f32, y: f32| {
            let i = (y as usize * w + x as usize) * 4;
            [bgra[i + 2], bgra[i + 1], bgra[i]]
        };
        let [surface, _] = surface_and_image(w, h);
        let mut harness = UiHarness::new(Variant::defaults("video-tile")[0].clone()).unwrap();
        let window = harness.open_sized(320., 180., move |_, app| {
            app.new(|_| PictureView(surface, || gpui::ObjectFit::Cover))
        });
        let img = harness.capture(window.into()).unwrap();
        // The middle 16:9 part of the picture is what the tile has room for.
        let (w, h) = (w as f32, h as f32);
        let (seen_w, seen_h) = (w.min(h * 16. / 9.), h.min(w * 9. / 16.));
        let mut compared = 0;
        for fx in [0.03, 0.1, 0.2, 0.3, 0.45, 0.55, 0.7, 0.8, 0.9, 0.97] {
            for fy in [0.03, 0.2, 0.45, 0.55, 0.8, 0.97] {
                let (x, y) = (
                    (w - seen_w) / 2. + fx * seen_w,
                    (h - seen_h) / 2. + fy * seen_h,
                );
                let want = source(x, y);
                // Not next to an edge between two colours.
                let near = [(-3., 0.), (3., 0.), (0., -3.), (0., 3.)];
                if near.iter().any(|(dx, dy)| {
                    source((x + dx).clamp(0., w - 1.), (y + dy).clamp(0., h - 1.)) != want
                }) {
                    continue;
                }
                let got = img.get_pixel(
                    (fx * img.width() as f32) as u32,
                    (fy * img.height() as f32) as u32,
                );
                let off = (0..3).map(|c| got.0[c].abs_diff(want[c])).max().unwrap();
                assert!(off <= 12, "{w}x{h} at {fx},{fy}: {got:?}, want {want:?}");
                compared += 1;
            }
        }
        assert!(compared >= 20, "{w}x{h}: only {compared} points compared");
    }
}

/// Settings › Calls device checks: a fixed camera list, a preview that shows
/// one colour-bar frame, and a meter at a fixed level; or both refused.
struct FakeDeviceCheck {
    deny: bool,
}

impl parla::device_check::DeviceCheck for FakeDeviceCheck {
    fn has_camera(&self) -> bool {
        true
    }
    fn cameras(&self) -> Vec<String> {
        vec!["FaceTime HD Camera".into()]
    }
    fn preview(
        &self,
        _: Option<String>,
        frames: std::sync::Arc<calls::frames::VideoFrames>,
        on_end: parla::device_check::OnEnd,
    ) -> Box<dyn Send> {
        if self.deny {
            on_end(parla::device_check::CheckEnd::Denied);
        } else {
            let bgra = calls::video::test_pattern(320, 180, 2).to_bgra();
            frames.put(&calls::frames::TileKey::own(), bgra.into());
        }
        Box::new(())
    }
    fn level(
        &self,
        _: Option<String>,
        mut on_level: parla::device_check::OnLevel,
        on_end: parla::device_check::OnEnd,
    ) -> Box<dyn Send> {
        if self.deny {
            on_end(parla::device_check::CheckEnd::Denied);
        } else {
            on_level(0.7);
        }
        Box::new(())
    }
}

/// How far the device scenarios scroll the Calls page (to its end).
const SETTINGS_CALLS_DEVICES_SCROLL: f32 = 2000.0;

/// The Calls page at its minimum width scrolled to Devices, with the camera
/// preview and the microphone test pressed.
fn settings_calls_devices(name: &str, deny: bool) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::device_check::DeviceChecks(std::sync::Arc::new(
                FakeDeviceCheck { deny },
            )))
        });
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{"calls": {"input_device": "USB Microphone", "camera": "FaceTime HD Camera"}}"#,
        )
        .unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            // Default height: the whole Devices section, meter to preview.
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Calls,
                    )
                })
            },
        );
        h.settle();
        h.app()
            .update(|cx| {
                w.update(cx, |v, _, cx| {
                    v.start_camera_preview(cx);
                    v.start_microphone_test(cx);
                })
            })
            .unwrap();
        h.settle();
        h.app()
            .update_window(w.into(), |_, window, cx| {
                let size = window.bounds().size;
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(size.width * 0.4, size.height * 0.5),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                            gpui::px(0.0),
                            gpui::px(-SETTINGS_CALLS_DEVICES_SCROLL),
                        )),
                        modifiers: gpui::Modifiers::none(),
                        touch_phase: gpui::TouchPhase::Moved,
                        source: gpui::ScrollSource::Pointer,
                    }),
                    cx,
                );
            })
            .unwrap();
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// The Calls page's devices with the preview showing a frame and the meter
/// lit (board SettingsCalls).
#[test]
fn settings_calls_devices_live() {
    settings_calls_devices("settings_calls_devices_live", false);
}

/// The Calls page's devices with camera and microphone access refused:
/// each offers Open System Settings.
#[test]
fn settings_calls_devices_denied() {
    settings_calls_devices("settings_calls_devices_denied", true);
}

/// Two signed-in workspaces whose sessions have not started, for pages
/// that list them.
fn two_workspaces(cx: &mut gpui::App) {
    use gpui::AppContext as _;
    parla::settings_window::install_host(cx);
    let factory = domain::test_support::FakeFactory::default();
    factory.set_accounts(
        [("W1", "Northwind Studio"), ("W2", "Fieldwork")]
            .into_iter()
            .map(|(id, name)| domain::AccountInfo {
                key: settings::WorkspaceKey::new("fake", id),
                name: std::sync::Arc::from(name),
                org: None,
                icon: None,
            })
            .collect(),
    );
    let mut registry = parla::providers::ProviderRegistry::new();
    registry.add(factory);
    let store: std::sync::Arc<dyn store::Store> =
        std::sync::Arc::new(store::MemoryStore::default());
    let w = cx.new(|cx| parla::workspaces::Workspaces::new(&registry, store, cx));
    cx.set_global(parla::workspaces::WorkspacesHandle(w));
}

/// The Workspaces and privacy page over two signed-in workspaces whose
/// sessions have not started (Sign in again shows).
#[test]
fn settings_accounts() {
    for v in Variant::defaults("settings_accounts") {
        // The two cards and the workspace list pass the 200 KB baseline limit
        // at the default size, so this page renders at the minimum size.
        settings_capture_sized(
            &v,
            "settings_accounts",
            false,
            true,
            parla::settings_window::Page::Workspaces,
            None,
            |cx| {
                two_workspaces(cx);
            },
        );
    }
}

/// Two connected workspaces, the second running without its cache.
struct StoreNotOpenHost;

impl parla::settings_window::SettingsHost for StoreNotOpenHost {
    fn accounts(&self, _: &gpui::App) -> Vec<parla::settings_window::AccountRow> {
        use parla::settings_window::{AccountRow, AccountStatus, StoreStatus};
        [
            ("W1", "Northwind Studio", StoreStatus::Open),
            ("W2", "Fieldwork", StoreStatus::NotOpen),
        ]
        .into_iter()
        .map(|(id, name, store)| AccountRow {
            info: domain::AccountInfo {
                key: settings::WorkspaceKey::new("fake", id),
                name: std::sync::Arc::from(name),
                org: None,
                icon: None,
            },
            status: AccountStatus::Connected,
            user: None,
            store,
        })
        .collect()
    }
}

/// The Workspaces and privacy page while one workspace's cache could not be
/// opened: the Local store card says Not open, not Encrypted (PAR-148).
#[test]
fn settings_accounts_store_not_open() {
    for v in Variant::defaults("settings_accounts_store_not_open") {
        settings_capture_sized(
            &v,
            "settings_accounts_store_not_open",
            false,
            true,
            parla::settings_window::Page::Workspaces,
            None,
            |cx| {
                parla::settings_window::install(cx, std::sync::Arc::new(StoreNotOpenHost));
            },
        );
    }
}

/// The Advanced page's "Right now" readout pinned to `readings`: no timer
/// runs and nothing is read from this machine.
fn pin_readout(readings: parla::settings_window::Readings) -> impl FnOnce(&mut gpui::App) {
    move |cx| cx.set_global(parla::settings_window::PinnedReadout(readings))
}

/// How far the Advanced page scrolls to show the readout at the minimum size.
const SETTINGS_ADVANCED_READOUT_SCROLL: f32 = 360.0;

/// Scrolls the Advanced page down to its "Right now" readout.
fn scroll_to_readout(
    _: &mut parla::settings_window::SettingsView,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<parla::settings_window::SettingsView>,
) {
    let size = window.bounds().size;
    window.dispatch_event(
        gpui::PlatformInput::Scroll(gpui::ScrollEvent {
            position: gpui::point(size.width * 0.6, size.height * 0.5),
            delta: gpui::ScrollDelta::Pixels(gpui::point(
                gpui::px(0.0),
                gpui::px(-SETTINGS_ADVANCED_READOUT_SCROLL),
            )),
            modifiers: gpui::Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        }),
        cx,
    );
}

/// The Advanced page with its defaults, the "Right now" readout's live values
/// and the danger zone.
#[test]
fn settings_advanced() {
    use parla::settings_window::{Reading, Readings};
    for v in Variant::defaults("settings_advanced") {
        // The minimum size keeps the PNG under the 200 KB baseline limit;
        // the page scrolls the readout into view.
        settings_capture_then(
            &v,
            "settings_advanced",
            false,
            true,
            parla::settings_window::Page::Advanced,
            None,
            pin_readout(Readings {
                memory_mb: Reading::Value(42.0),
                cpu_pct: Reading::Value(0.02),
                wakeups_per_min: Reading::Value(18.0),
            }),
            scroll_to_readout,
        );
    }
}

/// The Keymap page at the Settings window size: the defaults of this platform.
#[test]
fn settings_keymap() {
    for v in Variant::defaults("settings_keymap") {
        // Over the 200 KB baseline limit at the default size.
        settings_capture_sized(
            &v,
            "settings_keymap",
            false,
            true,
            parla::settings_window::Page::Keymap,
            None,
            |_| {},
        );
    }
}

/// The Keymap page with one binding of the user's (Reset) and a row recording
/// keys that another action already uses (the conflict banner).
#[test]
fn settings_keymap_recording() {
    let mac = cfg!(target_os = "macos");
    let (user_keys, taken) = if mac {
        ("cmd-alt-d", "cmd-k")
    } else {
        ("ctrl-alt-d", "ctrl-k")
    };
    for v in Variant::defaults("settings_keymap_recording") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            cx.set_global(parla::shortcuts::LiveKeymap {
                user: format!(
                    r#"[{{ "bindings": {{ "{user_keys}": "workspace::PauseNotifications" }} }}]"#
                ),
            })
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |window, app| {
                let view = app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Keymap,
                    )
                });
                view.update(app, |v, cx| {
                    v.begin_recording("workspace::SetStatus", window, cx);
                    v.recorded(taken.to_string(), cx);
                });
                view
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_keymap_recording",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The keyboard shortcuts sheet over the app ground, from this platform's
/// default keymap.
struct ShortcutsSheetStage(gpui::Entity<components::shortcuts_sheet::ShortcutsSheet>);

impl gpui::Render for ShortcutsSheetStage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        div()
            .flex()
            .justify_center()
            .size_full()
            .p(themes::metrics::SPACE_6)
            .bg(cx.theme().colors().background)
            .child(self.0.clone())
    }
}

#[test]
fn shortcuts_sheet() {
    for v in Variant::defaults("shortcuts_sheet") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT.into(),
            |_, app| {
                let mac = cfg!(target_os = "macos");
                let rows = parla::shortcuts::shortcuts(parla::shortcuts::DEFAULT_KEYMAP, "");
                let l = i18n::gpui::localizer(app);
                let groups = parla::shortcuts::sheet_groups(&l, &rows, mac);
                let open = if mac { "cmd-/" } else { "ctrl-/" };
                let sheet = app.new(|cx| {
                    components::shortcuts_sheet::ShortcutsSheet::new(groups, open, mac, cx)
                });
                app.new(|_| ShortcutsSheetStage(sheet))
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "shortcuts_sheet", &v, &img, Tolerance::default());
    }
}

#[test]
fn settings_general() {
    for v in Variant::defaults("settings_general") {
        settings_general_capture(&v, "settings_general", false);
    }
}

/// The General page as Linux shows it: the tray icon switch in place of the
/// Dock cards. At the minimum size, which keeps the PNG small.
#[test]
fn settings_general_linux_tray() {
    for v in Variant::defaults("settings_general_linux_tray") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::General,
                    )
                    .with_desktop_icon(parla::settings_window::DesktopIcon::Tray)
                    .with_link_handler(
                        parla::link_handler::LinkHandlerStatus::Unavailable(
                            parla::link_handler::Unavailable::Linux,
                        ),
                    )
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_general_linux_tray",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The General page with "Open conversation links in Parla" on, where macOS
/// lets Parla handle the providers' app links.
#[test]
fn settings_general_links_on() {
    for v in Variant::defaults("settings_general_links_on") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(&paths.settings, r#"{ "links": { "open_in_parla": true } }"#).unwrap();
        h.app()
            .update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::General,
                    )
                    .with_link_handler(parla::link_handler::LinkHandlerStatus::Available)
                })
            },
        );
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_general_links_on",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The General page where Parla cannot be the link handler (Windows: no icon
/// section): the switch is unavailable and says why. At the minimum size.
#[test]
fn settings_general_links_unavailable() {
    for v in Variant::defaults("settings_general_links_unavailable") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::General,
                    )
                    .with_desktop_icon(parla::settings_window::DesktopIcon::Hidden)
                    .with_link_handler(
                        parla::link_handler::LinkHandlerStatus::Unavailable(
                            parla::link_handler::Unavailable::Windows,
                        ),
                    )
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_general_links_unavailable",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn settings_general_en_xa() {
    for v in Variant::defaults("settings_general_en_xa") {
        settings_general_capture(&v, "settings_general_en_xa", true);
    }
}

/// A List file in its viewer window, at `LAYOUT_WINDOW_WIDTH` by `LAYOUT_WINDOW_HEIGHT`.
#[test]
fn list_view() {
    for v in Variant::defaults("list_view") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("list_view").unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_HEIGHT.into(),
            move |window, app| {
                app.new(|cx| stage::Stage::new(&s, StageOptions::default(), window, cx))
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "list_view", &v, &img, Tolerance::default());
    }
}

/// The thread pop-out window at its own size: the window header over the
/// thread panel, without the panel's own header.
#[test]
fn popout_thread() {
    for v in Variant::defaults("popout_thread") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("popout_thread").unwrap();
        let opts = StageOptions {
            popout: true,
            banner: Some(Box::new(|_, cx| -> AnyElement {
                let noop: parla::popout::HeaderAction =
                    std::rc::Rc::new(|_: &mut gpui::Window, _: &mut gpui::App| {});
                let actions = parla::popout::ThreadHeaderActions {
                    back: Some(noop.clone()),
                    follow: Some(false),
                    toggle_follow: Some(noop.clone()),
                    more_open: false,
                    toggle_more: Some(noop),
                    more: Vec::new(),
                };
                parla::popout::thread_header("#general \u{b7} Example Workspace", &actions, cx)
                    .into_any_element()
            })),
            ..Default::default()
        };
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_POPOUT_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT.into(),
            move |window, app| app.new(|cx| stage::Stage::new(&s, opts, window, cx)),
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "popout_thread", &v, &img, Tolerance::default());
    }
}

/// A direct message's pop-out window at its own size: the conversation header
/// is the titlebar (inset for the traffic lights) over timeline and composer.
#[test]
fn popout_dm() {
    for v in Variant::defaults("popout_dm") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name("popout_dm").unwrap();
        let opts = StageOptions {
            popout_conversation: true,
            ..Default::default()
        };
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_POPOUT_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_POPOUT_HEIGHT.into(),
            move |window, app| app.new(|cx| stage::Stage::new(&s, opts, window, cx)),
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "popout_dm", &v, &img, Tolerance::default());
    }
}

/// Serves the media viewer's images: the original of each file is a mock
/// screenshot (dark sidebar beside a light page), a rendition is a flat swatch.
struct ViewerFetcher;

/// The originals never arrive (the loading state).
struct StalledFetcher;

impl ::media::MediaFetcher for StalledFetcher {
    fn fetch(
        &self,
        src: &domain::ImageRef,
        max: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, ::media::MediaError>> {
        if matches!(src, domain::ImageRef::Provider(u) if u.0.ends_with("/dl")) {
            return Box::pin(futures::future::pending());
        }
        ::media::MediaFetcher::fetch(&ViewerFetcher, src, max)
    }
}

/// The originals fail (the failed card).
struct FailingFetcher;

impl ::media::MediaFetcher for FailingFetcher {
    fn fetch(
        &self,
        src: &domain::ImageRef,
        max: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, ::media::MediaError>> {
        if matches!(src, domain::ImageRef::Provider(u) if u.0.ends_with("/dl")) {
            return Box::pin(futures::future::ready(Err(::media::MediaError::Refused)));
        }
        ::media::MediaFetcher::fetch(&ViewerFetcher, src, max)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ViewerShot {
    Image,
    Zoomed,
    Loading,
    Failed,
    Pdf,
    /// Zoomed, with the pointer on a title bar button so its tooltip drops
    /// over the picture.
    Tooltip,
}

const SWATCHES: [[u8; 4]; 8] = [
    [46, 42, 102, 255],
    [255, 166, 17, 255],
    [23, 22, 47, 255],
    [254, 97, 41, 255],
    [31, 122, 85, 255],
    [241, 239, 236, 255],
    [253, 52, 89, 255],
    [58, 58, 120, 255],
];

fn viewer_png(img: image::RgbaImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn mock_screenshot() -> image::RgbaImage {
    image::RgbaImage::from_fn(1440, 900, |x, y| {
        let px = |c: [u8; 3]| image::Rgba([c[0], c[1], c[2], 255]);
        if x < 380 {
            let row = (y / 60, y % 60);
            if (1..8).contains(&row.0) && row.1 < 18 && x > 28 && x < 28 + 40 * (9 - row.0) {
                px([143, 140, 196])
            } else {
                px([23, 22, 47])
            }
        } else if (440..900).contains(&x) && (80..300).contains(&y) {
            px([23, 22, 47])
        } else if (940..1380).contains(&x) && (80..300).contains(&y) {
            px([33, 30, 76])
        } else if (440..1380).contains(&x) && (360..380).contains(&y) {
            px([211, 207, 200])
        } else {
            px([248, 247, 245])
        }
    })
}

impl ::media::MediaFetcher for ViewerFetcher {
    fn fetch(
        &self,
        src: &domain::ImageRef,
        _: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, ::media::MediaError>> {
        let domain::ImageRef::Provider(u) = src else {
            return Box::pin(futures::future::ready(Err(::media::MediaError::Refused)));
        };
        let u = u.0.to_string();
        let bytes = if u.ends_with("/dl") {
            viewer_png(mock_screenshot())
        } else {
            let n: usize = u
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or(0);
            viewer_png(image::RgbaImage::from_pixel(
                128,
                88,
                image::Rgba(SWATCHES[n % SWATCHES.len()]),
            ))
        };
        Box::pin(futures::future::ready(Ok(bytes)))
    }
}

/// Serves a small three-page PDF for any file.
struct PdfFetcher;

impl ::media::MediaFetcher for PdfFetcher {
    fn fetch(
        &self,
        _: &domain::ImageRef,
        _: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, ::media::MediaError>> {
        Box::pin(futures::future::ready(Ok(pdf_fixture::sample(3))))
    }
}

fn viewer_gallery() -> components::media_viewer::Gallery {
    use std::sync::Arc;
    let items = (0..8)
        .map(|i| {
            let url = |s: String| domain::RemoteUrl(Arc::from(s));
            components::media_viewer::ViewerItem {
                file: domain::FileRef {
                    id: domain::FileId(Arc::from(format!("F{i}"))),
                    name: Arc::from(if i == 2 {
                        "sidebar-contrast-study.png".to_string()
                    } else {
                        format!("shot-{i}.png")
                    }),
                    title: None,
                    mime: Arc::from("image/png"),
                    size: 1_258_291,
                    kind: domain::FileKind::Image,
                    thumbs: Arc::from([domain::Rendition {
                        url: url(format!("https://files.example/t{i}")),
                        width: 360,
                        height: 225,
                    }]),
                    animated: [].into(),
                    download: Some(url(format!("https://files.example/{i}/dl"))),
                    preview: None,
                    video: None,
                    tombstone: false,
                    lines: None,
                    ext: domain::ProviderExt::none(),
                },
                message: domain::test_support::msg("C1", &format!("1763030640.00000{i}"), "").id,
                sender: "Aiko Tanaka".into(),
                created: None,
            }
        })
        .collect();
    components::media_viewer::Gallery::new(items, 2).with_place(Some("#design-system".into()))
}

fn pdf_gallery() -> components::media_viewer::Gallery {
    let mut g = viewer_gallery();
    let mut item = g.current().unwrap().clone();
    item.file.name = std::sync::Arc::from("brand-guide.pdf");
    item.file.mime = std::sync::Arc::from("application/pdf");
    item.file.kind = domain::FileKind::Pdf;
    g = components::media_viewer::Gallery::new(vec![item], 0)
        .with_place(Some("#design-system".into()));
    g
}

/// The media viewer window at its own size on the third of eight images:
/// fitted, at actual size and panned, loading, failed, or a PDF's pages.
fn media_viewer_capture(name: &str, shot: ViewerShot) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().to_path_buf();
        // No workspace image cache: the strip loads through the viewer's own fetcher.
        struct NoHost;
        impl parla::media_viewer::ViewerHost for NoHost {
            fn download(&self, _: &domain::FileRef, _: &mut gpui::App) {}
            fn open_external(&self, _: &domain::FileRef, _: &mut gpui::App) {}
        }
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_MEDIA_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_MEDIA_HEIGHT.into(),
            move |_, app| {
                app.new(|cx| {
                    let fetcher: std::sync::Arc<dyn ::media::MediaFetcher> = match shot {
                        ViewerShot::Loading => std::sync::Arc::new(StalledFetcher),
                        ViewerShot::Failed => std::sync::Arc::new(FailingFetcher),
                        ViewerShot::Pdf => std::sync::Arc::new(PdfFetcher),
                        _ => std::sync::Arc::new(ViewerFetcher),
                    };
                    let gallery = if shot == ViewerShot::Pdf {
                        pdf_gallery()
                    } else {
                        viewer_gallery()
                    };
                    parla::media_viewer::MediaViewer::new(
                        gallery,
                        ::media::ViewerCache::new(fetcher, disk.join("viewer")),
                        std::rc::Rc::new(NoHost),
                        cx,
                    )
                })
            },
        );
        h.settle();
        if matches!(shot, ViewerShot::Zoomed | ViewerShot::Tooltip) {
            w.update(h.app(), |viewer, window, cx| {
                viewer.actual_size(window, cx);
                viewer.pan_for_tests((240.0, 120.0), window, cx);
            })
            .unwrap();
        }
        if shot == ViewerShot::Tooltip {
            h.settle();
            h.app()
                .update_window(w.into(), |_, window, cx| {
                    window.dispatch_event(
                        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                            // The "1:1" button, near its lower edge.
                            position: gpui::point(gpui::px(833.0), gpui::px(36.0)),
                            pressed_button: None,
                            modifiers: gpui::Modifiers::none(),
                        }),
                        cx,
                    );
                })
                .unwrap();
            h.settle();
            h.advance_clock(std::time::Duration::from_millis(600));
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn media_viewer_tooltip() {
    media_viewer_capture("media_viewer_tooltip", ViewerShot::Tooltip);
}

#[test]
fn media_viewer_image() {
    media_viewer_capture("media_viewer_image", ViewerShot::Image);
}

#[test]
fn media_viewer_zoomed() {
    media_viewer_capture("media_viewer_zoomed", ViewerShot::Zoomed);
}

#[test]
fn media_viewer_loading() {
    media_viewer_capture("media_viewer_loading", ViewerShot::Loading);
}

#[test]
fn media_viewer_failed() {
    media_viewer_capture("media_viewer_failed", ViewerShot::Failed);
}

#[test]
fn media_viewer_pdf() {
    media_viewer_capture("media_viewer_pdf", ViewerShot::Pdf);
}

/// A decoder stand-in for the viewer's clip: it only keeps the position.
struct StillClip(std::rc::Rc<std::cell::Cell<u64>>);

impl components::platform::VideoPlayer for StillClip {
    fn open(&mut self, _: &std::path::Path) -> Result<(), components::platform::ClipError> {
        Ok(())
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, ms: u64) {
        self.0.set(ms);
    }
    fn frame(&mut self) -> Option<components::platform::Frame> {
        None
    }
    fn position_ms(&self) -> u64 {
        self.0.get()
    }
}

/// A video clip opened in the media viewer from its card: paused at 0:32
/// at 1.5x with a caption showing, and the viewer's Full screen toggle.
#[test]
fn media_viewer_clip() {
    use std::sync::Arc;
    for v in Variant::defaults("media_viewer_clip") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().to_path_buf();
        struct NoHost;
        impl parla::media_viewer::ViewerHost for NoHost {
            fn download(&self, _: &domain::FileRef, _: &mut gpui::App) {}
            fn open_external(&self, _: &domain::FileRef, _: &mut gpui::App) {}
        }
        let mut item = viewer_gallery().current().unwrap().clone();
        item.file.name = Arc::from("walkthrough.mp4");
        item.file.mime = Arc::from("video/mp4");
        item.file.kind = domain::FileKind::Video;
        item.file.size = 8_200_000;
        item.file.thumbs = Arc::from([]);
        item.file.video = Some(domain::VideoInfo {
            mp4_low: Some(domain::RemoteUrl(Arc::from(
                "https://files.example/low.mp4",
            ))),
            duration_ms: Some(95_000),
            ..Default::default()
        });
        let file = item.file.clone();
        let gallery = components::media_viewer::Gallery::new(vec![item], 0)
            .with_place(Some("#design-system".into()));
        let still = || -> components::clip::PlayerFactory {
            let at = std::rc::Rc::new(std::cell::Cell::new(0));
            Box::new(move || Box::new(StillClip(at.clone())))
        };
        let mut card = components::clip::ClipController::new(&file, &disk, still());
        card.click();
        card.downloaded();
        card.seek_to(32_000);
        card.click();
        card.set_speed(3);
        card.set_volume(0.6);
        // Captions come along already loaded, as from the card.
        card.captions_loaded(components::vtt::parse(
            "WEBVTT\n\n00:30.000 --> 00:36.000\nThe sidebar keeps your sections where you left them.\n",
        ));
        card.toggle_captions();
        let handoff = card.handoff().expect("an open clip");
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_MEDIA_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_MEDIA_HEIGHT.into(),
            move |_, app| {
                app.new(|cx| {
                    let mut viewer = parla::media_viewer::MediaViewer::new(
                        gallery,
                        ::media::ViewerCache::new(
                            std::sync::Arc::new(ViewerFetcher),
                            disk.join("viewer"),
                        ),
                        std::rc::Rc::new(NoHost),
                        cx,
                    );
                    viewer.set_clip(handoff, still(), cx);
                    viewer
                })
            },
        );
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "media_viewer_clip", &v, &img, Tolerance::default());
    }
}

/// A neutral sign-in for the first-run screens (they never run it).
struct ExampleProviderSignIn;

impl components::sign_in::SignIn for ExampleProviderSignIn {
    fn provider_name(&self) -> String {
        "Example Chat".into()
    }
    fn notice(&self) -> Vec<components::sign_in::SignInText> {
        Vec::new()
    }
    fn options(&self) -> Vec<components::sign_in::SignInOption> {
        Vec::new()
    }
    fn run(
        &self,
        _: &str,
        _: Vec<(String, String)>,
        _: futures::channel::mpsc::UnboundedSender<components::workspace_picker::RefreshStep>,
        _: &dyn components::sign_in::SignInHost,
    ) -> components::sign_in::HostTask<
        Result<components::sign_in::SignInResult, components::sign_in::SignInError>,
    > {
        components::sign_in::host_ready(Ok(components::sign_in::SignInResult::Workspaces(
            Vec::new(),
        )))
    }
    fn sign_out(
        &self,
        _: &settings::WorkspaceKey,
    ) -> components::sign_in::HostTask<Result<(), String>> {
        components::sign_in::host_ready(Ok(()))
    }
}

/// A first-run screen at the main window's size, `setup` moving it to its step.
fn onboarding_capture(
    name: &str,
    setup: impl Fn(
        &mut components::onboarding::Onboarding,
        &mut gpui::Window,
        &mut gpui::Context<components::onboarding::Onboarding>,
    ) + Copy
    + 'static,
) {
    onboarding_capture_sized(name, themes::metrics::LAYOUT_WINDOW_HEIGHT, setup);
}

/// [`onboarding_capture`] in a window of this height (a state that needs less
/// of the screen keeps its golden small).
fn onboarding_capture_sized(
    name: &str,
    height: gpui::Pixels,
    setup: impl Fn(
        &mut components::onboarding::Onboarding,
        &mut gpui::Window,
        &mut gpui::Context<components::onboarding::Onboarding>,
    ) + Copy
    + 'static,
) {
    use components::onboarding::{Onboarding, ProviderCard};
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_WIDTH.into(),
            height.into(),
            move |window, app| {
                app.new(|cx| {
                    let screen = cx.new(|cx| {
                        components::sign_in::SignInScreen::new(
                            std::rc::Rc::new(ExampleProviderSignIn),
                            cx,
                        )
                    });
                    let providers = vec![ProviderCard {
                        name: "Example Chat".into(),
                        description: Some("Chats and threads".into()),
                        capabilities: &[
                            components::sign_in::Capability::Messages,
                            components::sign_in::Capability::Threads,
                        ],
                        logo: Some(components::sign_in::ProviderLogo::Parla),
                    }];
                    let mut ob = Onboarding::new(providers, screen, cx);
                    // A fixed version, so a release does not move the golden.
                    ob.set_version("0.4.0", cx);
                    setup(&mut ob, window, cx);
                    ob
                })
            },
        );
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn onboarding_welcome() {
    onboarding_capture("onboarding_welcome", |_, _, _| {});
}

#[test]
fn onboarding_provider() {
    onboarding_capture("onboarding_provider", |ob, _, cx| ob.next(cx));
}

/// Welcome with the language select open (the floating list).
#[test]
fn onboarding_language_open() {
    onboarding_capture_sized(
        "onboarding_language_open",
        themes::metrics::LAYOUT_WINDOW_MIN_HEIGHT,
        |ob, _, cx| ob.open_language(cx),
    );
}

/// Part way: the first workspace has its directory and is catching up, the
/// second waits.
#[test]
fn onboarding_first_sync() {
    use components::onboarding::{SyncProgress, WorkspaceSync};
    onboarding_capture("onboarding_first_sync", |ob, _, cx| {
        let row = |key: &str, name: &str| WorkspaceSync {
            key: key.into(),
            name: name.into(),
            progress: SyncProgress::default(),
        };
        ob.start_first_sync(
            vec![row("a/1", "Example Workspace"), row("a/2", "Fieldwork")],
            cx,
        );
        ob.set_sync(
            vec![
                WorkspaceSync {
                    key: "a/1".into(),
                    name: "Example Workspace".into(),
                    progress: SyncProgress {
                        store_ready: true,
                        directory: Some((38, 214)),
                        catch_up: Some((23, 61)),
                        failed: false,
                    },
                },
                WorkspaceSync {
                    key: "a/2".into(),
                    name: "Fieldwork".into(),
                    progress: SyncProgress {
                        store_ready: true,
                        ..Default::default()
                    },
                },
            ],
            cx,
        );
    });
}

/// Welcome sliding out and the provider picker sliding in, part way through
/// the stack's base duration.
#[test]
fn onboarding_transition() {
    use components::onboarding::{Onboarding, ProviderCard};
    for v in Variant::defaults("onboarding_transition") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app()
            .update(|app| components::set_motion(app, components::Motion::Live));
        let built: std::rc::Rc<std::cell::RefCell<Option<gpui::Entity<Onboarding>>>> =
            std::rc::Rc::default();
        let built_by_window = built.clone();
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_HEIGHT.into(),
            move |_, app| {
                let ob = app.new(|cx| {
                    let screen = cx.new(|cx| {
                        components::sign_in::SignInScreen::new(
                            std::rc::Rc::new(ExampleProviderSignIn),
                            cx,
                        )
                    });
                    let providers = vec![ProviderCard {
                        name: "Example Chat".into(),
                        description: Some("Chats and threads".into()),
                        capabilities: &[
                            components::sign_in::Capability::Messages,
                            components::sign_in::Capability::Threads,
                        ],
                        logo: Some(components::sign_in::ProviderLogo::Parla),
                    }];
                    let mut ob = Onboarding::new(providers, screen, cx);
                    ob.set_version("0.4.0", cx);
                    ob
                });
                *built_by_window.borrow_mut() = Some(ob.clone());
                ob
            },
        );
        // Welcome renders present first, so pushing the provider has an exit
        // to run. The draw after the push starts the transition clock.
        let _ = h.capture_frame(w.into()).unwrap();
        let ob = built.borrow().clone().expect("the onboarding view");
        h.app().update(|app| ob.update(app, |ob, cx| ob.next(cx)));
        let _ = h.capture_frame(w.into()).unwrap();
        h.advance_clock(themes::metrics::DURATION_BASE / 4);
        let img = h.capture_frame(w.into()).unwrap();
        assert_matches(
            SUITE,
            "onboarding_transition",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

/// The tour's second tip (the workspace rail) over a workspace.
struct TourStage {
    stage: gpui::Entity<stage::Stage>,
    tour: gpui::Entity<components::tour::Tour>,
}

impl gpui::Render for TourStage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        div()
            .relative()
            .size_full()
            .child(self.stage.clone())
            .child(self.tour.clone())
    }
}

/// The tour's first tip (the sidebar) with a config banner under the columns:
/// the spotlight ends where the sidebar does.
struct TourBannerStage {
    stage: gpui::Entity<stage::Stage>,
    tour: gpui::Entity<components::tour::Tour>,
}

impl gpui::Render for TourBannerStage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _, div};
        let colors = *cx.theme().colors();
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(self.stage.clone()))
            .child(parla::root_view::error_strip(
                &colors,
                themes::parla_tokens(cx.theme()).danger_soft,
                "settings.toml:3:5: expected a boolean",
            ))
            .child(self.tour.clone())
    }
}

#[test]
fn onboarding_tour_with_banner() {
    for v in Variant::defaults("onboarding_tour_banner") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open(|window, app| {
            let targets = components::tour::TourTargets::default();
            app.set_global(targets.clone());
            let s = scenario::by_name("rail_and_header").expect("scenario");
            let st = app.new(|cx| stage::Stage::new(&s, StageOptions::default(), window, cx));
            let tour = app.new(|cx| {
                components::tour::Tour::new(components::tour::TourLayout::default(), cx)
                    .with_targets(targets, cx)
            });
            app.new(|_| TourBannerStage { stage: st, tour })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "onboarding_tour_banner",
            &v,
            &img,
            Tolerance::default(),
        );
    }
}

#[test]
fn onboarding_tour() {
    for v in Variant::defaults("onboarding_tour") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open(|window, app| {
            // Measured like the app, so the ring ends below the "+" tile.
            let targets = components::tour::TourTargets::default();
            app.set_global(targets.clone());
            let s = scenario::by_name("rail_and_header").expect("scenario");
            let st = app.new(|cx| stage::Stage::new(&s, StageOptions::default(), window, cx));
            let keys = components::tour::TourKeys {
                workspace_first: "⌘1".into(),
                workspace_last: "⌘9".into(),
                switcher: "⌘K".into(),
                shortcuts: "⌘/".into(),
            };
            let tour = app.new(|cx| {
                let mut t =
                    components::tour::Tour::new(components::tour::TourLayout::default(), cx)
                        .with_keys(keys)
                        .with_targets(targets, cx);
                t.next(cx);
                t
            });
            app.new(|_| TourStage { stage: st, tour })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "onboarding_tour", &v, &img, Tolerance::default());
    }
}

/// The lock screen the idle lock (`storage.lock_after_minutes`) puts over a
/// window: title, what happened and Unlock.
#[test]
fn lock_screen() {
    struct Locked(Option<gpui::FocusHandle>);
    impl gpui::Render for Locked {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let focus = self.0.get_or_insert_with(|| cx.focus_handle()).clone();
            parla::idle_lock::cover(&focus, window, cx)
        }
    }
    for pseudo in [false, true] {
        let name = if pseudo {
            "lock_screen_en_xa"
        } else {
            "lock_screen"
        };
        for v in Variant::defaults(name) {
            let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
            if pseudo {
                h.app().update(|cx| {
                    let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
                    assert!(i18n::gpui::set_pref_with_os(
                        cx,
                        i18n::LocalePref::Code(xa),
                        &[]
                    ));
                });
            }
            // The pseudo-locale golden uses the smallest Settings window: the
            // case that wraps.
            let (width, height) = if pseudo {
                (
                    themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH,
                    themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT,
                )
            } else {
                (
                    themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH,
                    themes::metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT,
                )
            };
            let w = h.open_sized(width.into(), height.into(), |_, app| {
                app.new(|_| Locked(None))
            });
            let img = h.capture(w.into()).unwrap();
            assert_matches(SUITE, name, &v, &img, Tolerance::default());
        }
    }
}

/// A synthetic Rust file for the code viewer baseline.
const CODE_VIEWER_TEXT: &str = r#"//! Loads theme families from JSON in the documented shape.

use serde::Deserialize;
use crate::model::{Appearance, Theme, ThemeFamily};

/// Parse a family; unknown keys are ignored, bad colours dropped.
pub fn load(json: &str) -> Result<ThemeFamily, Error> {
    let raw: RawFamily = serde_json::from_str(json)?;
    Ok(raw.into_family())
}

impl RawFamily {
    fn into_family(self) -> ThemeFamily {
        let themes = self.themes.into_iter()
            .filter_map(|t| t.resolve().ok())
            .collect();
        ThemeFamily { name: self.name, themes }
    }
}

// Fallbacks follow the active theme's appearance.
fn fallback(a: Appearance) -> &'static str {
    match a { Appearance::Light => "Parla Light", Appearance::Dark => "Parla Dark" }
}

const MAX_BYTES: usize = 256 * 1024;
"#;

/// The code viewer window at its own size on a Rust file, with find open on
/// three matches (the second current).
#[test]
fn code_viewer() {
    code_viewer_capture("code_viewer", false, false);
}

/// The code viewer after "Open in editor" failed to run the user's editor
/// command: the status bar names the failure in the danger text colour.
#[test]
fn code_viewer_editor_failed() {
    code_viewer_capture("code_viewer_editor_failed", false, true);
}

/// The code viewer at its minimum width in the `en-XA` pseudo-locale, so the
/// header, toolbar, find bar and status bar fit 40% longer text.
#[test]
fn code_viewer_en_xa() {
    code_viewer_capture("code_viewer_en_xa", true, false);
}

fn code_viewer_capture(name: &str, narrow_pseudo: bool, editor_failed: bool) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        // A configured editor command that cannot start, copies in a temp dir.
        let _editor_dirs = editor_failed.then(|| {
            let cfg = tempfile::tempdir().unwrap();
            let paths = settings::ConfigPaths::at(cfg.path());
            std::fs::write(
                &paths.settings,
                r#"{"composer":{"external_editor":"nope --wait"}}"#,
            )
            .unwrap();
            let drafts = tempfile::tempdir().unwrap();
            let dir = drafts.path().to_path_buf();
            h.app().update(|cx| {
                cx.set_global(settings::SettingsStore::load(paths));
                cx.set_global(components::external_editor::EditorHost {
                    spawn: std::sync::Arc::new(|_, _| {
                        Err(std::io::Error::other("no such program"))
                    }),
                    open: Some(std::sync::Arc::new(|_| {})),
                    var: std::sync::Arc::new(|_| None),
                    dir,
                });
            });
            (cfg, drafts)
        });
        if narrow_pseudo {
            h.app().update(|cx| {
                let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
                assert!(i18n::gpui::set_pref_with_os(
                    cx,
                    i18n::LocalePref::Code(xa),
                    &[]
                ));
            });
        }
        let (width, height) = if narrow_pseudo {
            (
                themes::metrics::LAYOUT_WINDOW_MEDIA_MIN_WIDTH,
                themes::metrics::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT,
            )
        } else {
            (
                themes::metrics::LAYOUT_WINDOW_MEDIA_WIDTH,
                themes::metrics::LAYOUT_WINDOW_MEDIA_HEIGHT,
            )
        };
        struct NoHost;
        impl parla::code_viewer::CodeHost for NoHost {
            fn download(&self, _: &domain::FileRef, _: &mut gpui::App) {}
        }
        let w = h.open_sized(width.into(), height.into(), move |window, app| {
            app.new(|cx| {
                let mut g = viewer_gallery();
                let mut item = g.current().unwrap().clone();
                item.file.name = std::sync::Arc::from("theme_loader.rs");
                item.file.mime = std::sync::Arc::from("text/plain");
                item.file.kind = domain::FileKind::Snippet;
                item.file.size = CODE_VIEWER_TEXT.len() as u64;
                item.file.preview = Some(std::sync::Arc::from(CODE_VIEWER_TEXT));
                g = components::media_viewer::Gallery::new(vec![item], 0)
                    .with_place(Some("#eng-desktop".into()));
                parla::code_viewer::CodeViewer::new(g, None, std::rc::Rc::new(NoHost), window, cx)
            })
        });
        h.settle();
        w.update(h.app(), |viewer, window, cx| {
            viewer.find_text("theme", window, cx)
        })
        .unwrap();
        // The scan runs off the UI thread; step once it has landed.
        h.settle();
        w.update(h.app(), |viewer, _, cx| viewer.find_next(cx))
            .unwrap();
        h.settle();
        if editor_failed {
            w.update(h.app(), |viewer, _, cx| viewer.open_in_editor(cx))
                .unwrap();
            h.settle();
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

const HTML_DECK: &str = r#"<!doctype html>
<html lang="en">
<head>
  <title>Quarterly review</title>
  <style>h1 { font: 600 32px system-ui }</style>
</head>
<body>
  <h1>Quarterly review</h1>
  <p>Three things went well.</p>
</body>
</html>
"#;

/// An HTML file shown rendered: the Preview / Code choice and the status bar
/// note. The page itself is a native view, which a headless capture cannot
/// show, so the body is empty here.
#[test]
fn code_viewer_html() {
    html_viewer_capture("code_viewer_html", true, false);
}

/// "Load remote content" was pressed: the status bar says what the sender
/// learns, and asks.
#[test]
fn code_viewer_html_remote() {
    html_viewer_capture("code_viewer_html_remote", true, false);
}

/// The same question at the minimum width in the `en-XA` pseudo-locale: it
/// has the status bar to itself.
#[test]
fn code_viewer_html_remote_en_xa() {
    html_viewer_capture("code_viewer_html_remote_en_xa", true, true);
}

/// After the yes: the note says what is on, and the button is gone.
#[test]
fn code_viewer_html_remote_on() {
    html_viewer_capture("code_viewer_html_remote_on", true, false);
}

/// The code of an HTML file at the minimum width in the `en-XA`
/// pseudo-locale: the choice fits beside the other tools.
#[test]
fn code_viewer_html_code_en_xa() {
    html_viewer_capture("code_viewer_html_code_en_xa", true, true);
}

/// An HTML file where there is no web view (Windows and Linux): its code,
/// and why in the status bar.
#[test]
fn code_viewer_html_unavailable() {
    html_viewer_capture("code_viewer_html_unavailable", false, false);
}

/// `narrow` is the minimum width in the `en-XA` pseudo-locale. The names with
/// `remote` ask for remote content; the others show the code when narrow.
fn html_viewer_capture(name: &str, available: bool, narrow: bool) {
    use parla::html_preview::{Factory, Previews};
    let remote = name.contains("remote");
    struct Page;
    impl components::plugin_web::WebSurface for Page {
        fn set_bounds(&self, _: gpui::Bounds<gpui::Pixels>) {}
        fn set_visible(&self, _: bool) {}
        fn load_url(&self, _: &str) {}
    }
    struct NoHost;
    impl parla::code_viewer::CodeHost for NoHost {
        fn download(&self, _: &domain::FileRef, _: &mut gpui::App) {}
    }
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        h.app().update(|cx| {
            let page: Factory = std::rc::Rc::new(|_, _, _, _, _| Some(Box::new(Page)));
            cx.set_global(Previews(available.then_some(page)));
            if narrow {
                let xa: i18n::LanguageIdentifier = i18n::PSEUDO.parse().unwrap();
                assert!(i18n::gpui::set_pref_with_os(
                    cx,
                    i18n::LocalePref::Code(xa),
                    &[]
                ));
            }
        });
        let (width, height) = if narrow {
            (
                themes::metrics::LAYOUT_WINDOW_MEDIA_MIN_WIDTH,
                themes::metrics::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT,
            )
        } else {
            (
                themes::metrics::LAYOUT_WINDOW_MEDIA_WIDTH,
                themes::metrics::LAYOUT_WINDOW_MEDIA_HEIGHT,
            )
        };
        let w = h.open_sized(width.into(), height.into(), move |window, app| {
            app.new(|cx| {
                let mut item = viewer_gallery().current().unwrap().clone();
                item.file.name = std::sync::Arc::from("quarterly-review.html");
                item.file.mime = std::sync::Arc::from("text/html");
                item.file.kind = domain::FileKind::Other;
                item.file.size = HTML_DECK.len() as u64;
                item.file.preview = Some(std::sync::Arc::from(HTML_DECK));
                let g = components::media_viewer::Gallery::new(vec![item], 0)
                    .with_place(Some("#eng-desktop".into()));
                parla::code_viewer::CodeViewer::new(g, None, std::rc::Rc::new(NoHost), window, cx)
            })
        });
        h.settle();
        if narrow && !remote {
            w.update(h.app(), |viewer, window, cx| {
                viewer.set_preview(false, window, cx)
            })
            .unwrap();
            h.settle();
        }
        if remote {
            w.update(h.app(), |viewer, window, cx| {
                viewer.ask_remote(window, cx);
                if name.ends_with("_on") {
                    viewer.answer_remote(true, window, cx);
                }
            })
            .unwrap();
            h.settle();
        }
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// A picture avatar is clipped by its own corner radius. GPUI's
/// `overflow_hidden` clips to a rectangle, so the image needs the frame's
/// radius or its square corners escape the rounded border. This checks the
/// painted pixels: a golden image would hide a change this small under its
/// 0.1% tolerance.
#[test]
fn picture_avatar_corners_are_rounded() {
    use std::io::Cursor;
    use std::sync::Arc;

    use ::media::{ImageCache, MediaError, MediaFetcher};
    use domain::ImageRef;
    use futures::future::{BoxFuture, ready};
    use gpui::{Context, Render, Window};
    use image::{ImageFormat, Rgba, RgbaImage};

    struct Solid;

    impl MediaFetcher for Solid {
        fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
            let mut png = Cursor::new(Vec::new());
            RgbaImage::from_pixel(72, 72, Rgba([200, 90, 60, 255]))
                .write_to(&mut png, ImageFormat::Png)
                .expect("png");
            Box::pin(ready(Ok(png.into_inner())))
        }
    }

    struct Host(ImageRef);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            components::message_row::avatar_sized(
                "Ada Lovelace",
                cx.theme(),
                themes::metrics::LAYOUT_AVATAR_LG,
                Some(&self.0),
            )
        }
    }

    for v in Variant::defaults("picture_avatar_corners") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let pic = ImageRef::Web(Arc::from("https://avatars.example.test/ada.png"));
        h.app().update(|app| {
            app.set_global(ImageCache::new(
                Arc::new(Solid),
                dir.path().to_path_buf(),
                8 << 20,
            ));
        });
        let size: f32 = themes::metrics::LAYOUT_AVATAR_LG.into();
        let w = h.open_sized(size, size, move |_, app| app.new(|_| Host(pic.clone())));
        h.settle();
        h.settle();
        let img = h.capture(w.into()).unwrap();
        let centre = *img.get_pixel(img.width() / 2, img.height() / 2);
        // Inside the corner arc, where a square-clipped picture still reaches:
        // 4 logical pixels in, at the variant's scale (2x on macOS, 1x on Linux).
        let probe = (4.0 * v.scale) as u32;
        let corner = *img.get_pixel(probe, probe);
        assert_eq!(centre, Rgba([200, 90, 60, 255]), "picture at the centre");
        assert_ne!(corner, centre, "the picture must not reach the corner");
    }
}

/// Counts the blue corner patches of the test pictures (`edge-*` in the
/// stage's fetcher) that stay square: a patch whose bounding box has all four
/// corners blue was not clipped by the avatar's rounded edge. Patches under
/// 10 logical square pixels (40 device pixels at 2x, 10 at 1x) are noise.
/// Returns `(patches, square_patches)`.
fn square_picture_corners(img: &image::RgbaImage, scale: f32) -> (usize, usize) {
    let min_pixels = (10.0 * scale * scale) as usize;
    let blue = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        p[2] > 90 && p[2] < 150 && p[0] < 30 && p[1] < 30
    };
    let (w, h) = img.dimensions();
    let mut seen = vec![false; (w * h) as usize];
    let (mut patches, mut square) = (0, 0);
    for y0 in 0..h {
        for x0 in 0..w {
            if seen[(y0 * w + x0) as usize] || !blue(x0, y0) {
                continue;
            }
            let (mut lo, mut hi) = ((x0, y0), (x0, y0));
            let mut stack = vec![(x0, y0)];
            seen[(y0 * w + x0) as usize] = true;
            let mut n = 0;
            while let Some((x, y)) = stack.pop() {
                n += 1;
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < w && ny < h && !seen[(ny * w + nx) as usize] && blue(nx, ny) {
                        seen[(ny * w + nx) as usize] = true;
                        stack.push((nx, ny));
                    }
                }
            }
            if n < min_pixels {
                continue;
            }
            patches += 1;
            if blue(lo.0, lo.1) && blue(hi.0, lo.1) && blue(lo.0, hi.1) && blue(hi.0, hi.1) {
                square += 1;
            }
        }
    }
    (patches, square)
}

fn pictures_stay_inside_their_corners(name: &str, at_least: usize) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = scenario::by_name(name).unwrap_or_else(|| panic!("no scenario {name}"));
        let img = stage::capture(&mut h, s, StageOptions::default()).unwrap();
        let (patches, square) = square_picture_corners(&img, v.scale);
        assert!(
            patches >= at_least,
            "{name}: only {patches} picture patches drawn"
        );
        assert_eq!(square, 0, "{name}: {square} picture corners stay square");
    }
}

/// Members with pictures in the channel details list and in the message list.
#[test]
fn profile_pictures() {
    pictures_stay_inside_their_corners("profile_pictures", 12);
}

/// An app author with a picture shows it, not the server mark (PAR-207).
#[test]
fn app_picture_is_drawn() {
    pictures_stay_inside_their_corners("timeline_app_card", 1);
}

/// The People cards with pictures, one of them wider than tall.
#[test]
fn people_directory_pictures() {
    pictures_stay_inside_their_corners("people_directory_pictures", 8);
}

/// Settings › AI with its defaults: off, Ollama on localhost.
#[test]
fn settings_ai_off() {
    for v in Variant::defaults("settings_ai_off") {
        settings_capture_sized(
            &v,
            "settings_ai_off",
            false,
            true,
            parla::settings_window::Page::Ai,
            None,
            |_| {},
        );
    }
}

/// Settings › AI over two workspaces, one opted in, on a cloud provider:
/// the "Opt in" rows (board SettingsAI, per workspace).
#[test]
fn settings_ai_workspaces() {
    for v in Variant::defaults("settings_ai_workspaces") {
        settings_capture_sized(
            &v,
            "settings_ai_workspaces",
            false,
            true,
            parla::settings_window::Page::Ai,
            Some(r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"] } }"#),
            |cx| {
                two_workspaces(cx);
                cx.set_global(parla::ai_backend::AiClients::new(|_| {
                    Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
                }))
            },
        );
    }
}

/// The end of Settings › AI: the privacy card with "Never send DMs to
/// remote providers", on a cloud provider.
#[test]
fn settings_ai_privacy() {
    for v in Variant::defaults("settings_ai_privacy") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{ "ai": { "enabled": true, "provider": "anthropic",
                "cloud_consent": ["anthropic"], "opted_in": ["fake/W1"] } }"#,
        )
        .unwrap();
        h.app().update(|cx| {
            two_workspaces(cx);
            cx.set_global(settings::SettingsStore::load(paths));
            cx.set_global(parla::ai_backend::AiClients::new(|_| {
                Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
            }));
        });
        let w = h.open_sized(
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Ai,
                    )
                })
            },
        );
        h.settle();
        scroll_settings(&mut h, w.into(), SETTINGS_AI_END_SCROLL);
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "settings_ai_privacy", &v, &img, Tolerance::default());
        drop(dir);
    }
}

/// Past the end of the AI page: the scroll stops at the bottom.
const SETTINGS_AI_END_SCROLL: f32 = 5000.0;

/// A model server that lists two models, pinned so the golden never depends
/// on one running on the machine.
struct TwoModels;

impl ai::AiClient for TwoModels {
    fn list_models(&self) -> futures::future::BoxFuture<'_, Result<Vec<ai::Model>, ai::AiError>> {
        Box::pin(async {
            Ok(vec![
                ai::Model {
                    id: "llama3.1:latest".into(),
                },
                ai::Model {
                    id: "nomic-embed-text:latest".into(),
                },
            ])
        })
    }
    fn chat(
        &self,
        _: ai::ChatRequest,
    ) -> futures::future::BoxFuture<'_, Result<ai::Tokens, ai::AiError>> {
        Box::pin(async { Err(ai::AiError::BadResponse) })
    }
    fn embed(
        &self,
        _: &str,
        _: Vec<String>,
    ) -> futures::future::BoxFuture<'_, Result<Vec<Vec<f32>>, ai::AiError>> {
        Box::pin(async { Err(ai::AiError::BadResponse) })
    }
}

/// Settings › AI on, with Ollama connected and both models chosen.
#[test]
fn settings_ai_on() {
    for v in Variant::defaults("settings_ai_on") {
        settings_capture_sized(
            &v,
            "settings_ai_on",
            false,
            false,
            parla::settings_window::Page::Ai,
            Some(
                r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "model": "llama3.1:latest",
                    "embeddings_model": "nomic-embed-text:latest" } }"#,
            ),
            |cx| {
                two_workspaces(cx);
                cx.set_global(parla::ai_backend::AiClients::new(|_| {
                    Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
                }))
            },
        );
    }
}

/// Turns the wheel `by` points down over a settings page.
fn scroll_settings(h: &mut UiHarness, w: gpui::AnyWindowHandle, by: f32) {
    h.app()
        .update_window(w, |_, window, cx| {
            let size = window.bounds().size;
            window.dispatch_event(
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: gpui::point(size.width * 0.6, size.height * 0.5),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-by))),
                    modifiers: gpui::Modifiers::none(),
                    touch_phase: gpui::TouchPhase::Moved,
                    source: gpui::ScrollSource::Pointer,
                }),
                cx,
            );
        })
        .unwrap();
}

/// How far [`settings_ai_semantic`] scrolls the AI page.
const SETTINGS_AI_SEMANTIC_SCROLL: f32 = 900.0;

/// Settings › AI › Semantic search on (board SettingsAI, Embeddings): the
/// switch and the per-workspace index table, one workspace done, one
/// indexing, one paused. The progress is pinned; nothing runs.
#[test]
fn settings_ai_semantic() {
    use parla::semantic_index::{IndexState, WorkspaceIndex};
    for v in Variant::defaults("settings_ai_semantic") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1", "fake/W2", "fake/W3"], "model": "llama3.1:latest",
                "embeddings_model": "nomic-embed-text:latest", "semantic_search": true } }"#,
        )
        .unwrap();
        h.app().update(|cx| {
            parla::settings_window::install_host(cx);
            cx.set_global(settings::SettingsStore::load(paths));
            cx.set_global(parla::ai_backend::AiClients::new(|_| {
                Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
            }));
            let row = |id: &str, name: &str, indexed, total, bytes, state| WorkspaceIndex {
                workspace: settings::WorkspaceKey::new("fake", id),
                name: name.into(),
                stats: store::VectorStats {
                    indexed,
                    total,
                    bytes,
                },
                state,
            };
            parla::semantic_index::pin_rows(
                vec![
                    row(
                        "W1",
                        "Northwind Studio",
                        20000,
                        20000,
                        62_400_000,
                        IndexState::Done,
                    ),
                    row(
                        "W2",
                        "Fieldwork",
                        7440,
                        12000,
                        23_200_000,
                        IndexState::Indexing,
                    ),
                    row("W3", "Open Source Club", 0, 3100, 0, IndexState::Paused),
                ],
                cx,
            );
        });
        let w = h.open_sized(
            // The minimum size keeps the PNG under the 200 KB limit.
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Ai,
                    )
                })
            },
        );
        h.settle();
        scroll_settings(&mut h, w.into(), SETTINGS_AI_SEMANTIC_SCROLL);
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_ai_semantic",
            &v,
            &img,
            Tolerance::default(),
        );
        drop(dir);
    }
}

/// Settings › AI › Semantic search on: one workspace whose Remove index is
/// still clearing. The progress is pinned; nothing runs.
#[test]
fn settings_ai_removing() {
    use parla::semantic_index::{IndexState, WorkspaceIndex};
    for v in Variant::defaults("settings_ai_removing") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path());
        std::fs::write(
            &paths.settings,
            r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "model": "llama3.1:latest",
                "embeddings_model": "nomic-embed-text:latest", "semantic_search": true } }"#,
        )
        .unwrap();
        h.app().update(|cx| {
            parla::settings_window::install_host(cx);
            cx.set_global(settings::SettingsStore::load(paths));
            cx.set_global(parla::ai_backend::AiClients::new(|_| {
                Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
            }));
            parla::semantic_index::pin_rows(
                vec![WorkspaceIndex {
                    workspace: settings::WorkspaceKey::new("fake", "W1"),
                    name: "Northwind Studio".into(),
                    stats: store::VectorStats {
                        indexed: 7440,
                        total: 12000,
                        bytes: 23_200_000,
                    },
                    state: IndexState::Removing,
                }],
                cx,
            );
        });
        let w = h.open_sized(
            // The minimum size keeps the PNG under the 200 KB limit.
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH.into(),
            themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT.into(),
            move |_, app| {
                app.new(|_| {
                    parla::settings_window::view_on(
                        std::path::PathBuf::from("/example/parla/settings.json"),
                        "0.4.0".into(),
                        parla::settings_window::Page::Ai,
                    )
                })
            },
        );
        h.settle();
        scroll_settings(&mut h, w.into(), SETTINGS_AI_SEMANTIC_SCROLL);
        h.settle();
        let img = h.capture(w.into()).unwrap();
        assert_matches(
            SUITE,
            "settings_ai_removing",
            &v,
            &img,
            Tolerance::default(),
        );
        drop(dir);
    }
}

/// Settings › AI on an OpenAI-compatible server: the API key field, empty
/// (`saved` false) or with a key saved for this server. The keychain is an
/// in-memory one, so nothing on the machine decides what the golden shows.
fn settings_ai_key_capture(name: &str, saved: bool) {
    for v in Variant::defaults(name) {
        settings_capture_sized(
            &v,
            name,
            false,
            false,
            parla::settings_window::Page::Ai,
            Some(
                r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "openai_compatible",
                    "endpoint": "http://localhost:8080/v1", "model": "llama3.1:latest" } }"#,
            ),
            move |cx| {
                let secrets = parla::secret_store::AppSecrets::new(std::sync::Arc::new(
                    parla::secret_store::MemoryKeychain::new(),
                ));
                if saved {
                    futures::executor::block_on(
                        secrets.set("ai/localhost:8080", domain::SecretText::new("sk-example")),
                    )
                    .unwrap();
                }
                cx.set_global(secrets);
                cx.set_global(parla::ai_backend::AiClients::new(|_| {
                    Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
                }))
            },
        );
    }
}

#[test]
fn settings_ai_key() {
    settings_ai_key_capture("settings_ai_key", false);
}

#[test]
fn settings_ai_key_saved() {
    settings_ai_key_capture("settings_ai_key_saved", true);
}

/// A cloud API that lists two Claude models, pinned like [`TwoModels`].
struct ClaudeModels;

impl ai::AiClient for ClaudeModels {
    fn list_models(&self) -> futures::future::BoxFuture<'_, Result<Vec<ai::Model>, ai::AiError>> {
        Box::pin(async {
            Ok(vec![
                ai::Model {
                    id: "claude-sonnet-4-5".into(),
                },
                ai::Model {
                    id: "claude-haiku-4-5".into(),
                },
            ])
        })
    }
    fn chat(
        &self,
        _: ai::ChatRequest,
    ) -> futures::future::BoxFuture<'_, Result<ai::Tokens, ai::AiError>> {
        Box::pin(async { Err(ai::AiError::BadResponse) })
    }
    fn embed(
        &self,
        _: &str,
        _: Vec<String>,
    ) -> futures::future::BoxFuture<'_, Result<Vec<Vec<f32>>, ai::AiError>> {
        Box::pin(async { Err(ai::AiError::BadResponse) })
    }
}

/// Settings › AI on Anthropic after consent: the Remote cards, no endpoint
/// field, the key saved in an in-memory keychain and the cloud warning.
#[test]
fn settings_ai_cloud() {
    for v in Variant::defaults("settings_ai_cloud") {
        settings_capture_sized(
            &v,
            "settings_ai_cloud",
            false,
            false,
            parla::settings_window::Page::Ai,
            Some(
                r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "provider": "anthropic",
                    "cloud_consent": ["anthropic"], "model": "claude-haiku-4-5" } }"#,
            ),
            |cx| {
                let secrets = parla::secret_store::AppSecrets::new(std::sync::Arc::new(
                    parla::secret_store::MemoryKeychain::new(),
                ));
                futures::executor::block_on(
                    secrets.set("ai/anthropic", domain::SecretText::new("sk-ant-example")),
                )
                .unwrap();
                cx.set_global(secrets);
                cx.set_global(parla::ai_backend::AiClients::new(|_| {
                    Ok(std::sync::Arc::new(ClaudeModels) as std::sync::Arc<dyn ai::AiClient>)
                }))
            },
        );
    }
}

/// The one-time consent dialog a press on the Anthropic card opens.
#[test]
fn settings_ai_consent() {
    for v in Variant::defaults("settings_ai_consent") {
        settings_capture_then(
            &v,
            "settings_ai_consent",
            false,
            true,
            parla::settings_window::Page::Ai,
            Some(
                r#"{ "ai": { "enabled": true, "opted_in": ["fake/W1"], "model": "llama3.1:latest" } }"#,
            ),
            |cx| {
                cx.set_global(parla::ai_backend::AiClients::new(|_| {
                    Ok(std::sync::Arc::new(TwoModels) as std::sync::Arc<dyn ai::AiClient>)
                }))
            },
            |view, window, cx| view.press_ai_provider(settings::AiProvider::Anthropic, window, cx),
        );
    }
}

/// The AI provider error cards (the ErrorStates board, frame e): Ollama not
/// reachable, and a model that is not installed with its pull command.
struct AiProblems;

impl gpui::Render for AiProblems {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use components::ai_problem::{AiProblem, AiProblemActions, ai_problem_card};
        let noop = || -> components::ai_problem::AiAction { std::rc::Rc::new(|_, _| {}) };
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_5)
            .p(themes::metrics::SPACE_5)
            .bg(cx.theme().colors().background)
            .child(ai_problem_card(
                "reachable",
                &AiProblem::NotReachable {
                    provider: "Ollama".into(),
                    endpoint: "localhost:11434".into(),
                },
                AiProblemActions {
                    open_settings: Some(noop()),
                    retry: Some(noop()),
                    other_model: None,
                    check_key: None,
                },
                cx,
            ))
            .child(ai_problem_card(
                "model",
                &AiProblem::ModelNotInstalled {
                    model: "llama3.1".into(),
                    install_command: Some("ollama pull llama3.1".into()),
                },
                AiProblemActions {
                    open_settings: None,
                    retry: None,
                    other_model: Some(noop()),
                    check_key: None,
                },
                cx,
            ))
    }
}

#[test]
fn ai_provider_errors() {
    for v in Variant::defaults("ai_provider_errors") {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(444.0, 280.0, |_, app| app.new(|_| AiProblems));
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, "ai_provider_errors", &v, &img, Tolerance::default());
    }
}

/// The single-workspace catch-up (board CatchupWorkspace) with fixed data:
/// the view only draws what the app streams in, so no model is involved.
fn catch_up_data(stage: &str) -> components::catch_up::CatchUpData {
    use components::catch_up::{
        CatchUpChannel, CatchUpData, CatchUpPerson, CatchUpStatus, CatchUpTopics, SummaryState,
    };
    use domain::test_support::{cid, ts};
    let channel =
        |id: &str, label: &str, messages: u32, mentions: u32, bullets: &[&str]| CatchUpChannel {
            conversation: cid(id),
            label: label.to_string().into(),
            kind: domain::ConversationKind::Channel,
            messages,
            mentions,
            latest: Some(ts("1700000300.000000")),
            state: SummaryState::Done,
            bullets: bullets.iter().map(|b| b.to_string().into()).collect(),
        };
    let mut d = CatchUpData::new("Northwind Studio");
    d.model = Some("llama3.1".into());
    d.channels = vec![
        channel(
            "C1",
            "design-system",
            18,
            2,
            &[
                "Agreed on five accent presets for v0.1; free picker deferred.",
                "Priya showed a minimal personal theme override; hot reload confirmed.",
                "Open question for you: dark sidebar muted text contrast.",
            ],
        ),
        channel(
            "C2",
            "releases",
            11,
            0,
            &[
                "Notarisation failed twice on a missing entitlement; Jonas has a fix and retries tonight.",
                "Release notes draft is ready for review.",
            ],
        ),
        channel(
            "C3",
            "eng-desktop",
            4,
            0,
            &["Keymap defaults for Linux are settled."],
        ),
    ];
    d.people = vec![
        CatchUpPerson {
            name: "Jonas Weber".into(),
            initials: "JW".into(),
            detail: "2 mentions · #design-system".into(),
            conversation: cid("C1"),
        },
        CatchUpPerson {
            name: "Priya Raman".into(),
            initials: "PR".into(),
            detail: "Direct message".into(),
            conversation: cid("D1"),
        },
    ];
    match stage {
        "summaries" => {
            d.topics = CatchUpTopics::Ready(vec![
                ("Accent presets".into(), 14),
                ("0.1.0 notarisation".into(), 11),
                ("Keymap defaults".into(), 4),
            ]);
            d.status = CatchUpStatus::Ready;
        }
        "loading" => {
            d.channels[1].state = SummaryState::Writing;
            d.channels[1].bullets.truncate(1);
            d.channels[2].state = SummaryState::Waiting;
            d.channels[2].bullets.clear();
            d.channels[2].messages = 0;
            d.status = CatchUpStatus::Generating;
        }
        _ => {
            for c in &mut d.channels {
                c.state = SummaryState::Skipped;
                c.bullets.clear();
            }
            d.status = CatchUpStatus::Problem(components::ai_problem::AiProblem::NotReachable {
                provider: "Ollama".into(),
                endpoint: "localhost:11434".into(),
            });
        }
    }
    d
}

fn catch_up_capture(name: &str, stage: &'static str) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(880.0, 560.0, move |_, app| {
            app.new(|cx| components::catch_up::CatchUpView::new(catch_up_data(stage), cx))
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// Every unread conversation summarised, the topics row and Mentioned you.
#[test]
fn catch_up_summaries() {
    catch_up_capture("catch_up_summaries", "summaries");
}

/// Summaries streaming in: one done, one being written, one waiting.
#[test]
fn catch_up_loading() {
    catch_up_capture("catch_up_loading", "loading");
}

/// The model server is not reachable: the error card above the cards.
#[test]
fn catch_up_error() {
    catch_up_capture("catch_up_error", "error");
}

/// The cross-workspace catch-up (board CatchupAll) with fixed data: three
/// workspaces, their chips, Needs your reply, action items and threads.
fn catch_up_all_data(stage: &str) -> components::catch_up_all::CatchUpAllData {
    use components::catch_up::{CatchUpStatus, SummaryState};
    use components::catch_up_all::{
        ActionItems, CatchUpAllData, CatchUpBullet, CatchUpPeriod, CatchUpWorkspace,
        FollowedThread, NeedsReply, WorkspaceChip,
    };
    use domain::test_support::{cid, ts};
    let key = |id: &str| settings::WorkspaceKey::new("fake", id);
    let bullet = |text: &str, source: &str| CatchUpBullet {
        text: text.to_string().into(),
        source: source.to_string().into(),
        conversation: cid("C1"),
    };
    let ws = |id: &str,
              name: &str,
              initials: &str,
              messages: u32,
              chip: WorkspaceChip,
              bullets: Vec<CatchUpBullet>| CatchUpWorkspace {
        key: key(id),
        name: name.to_string().into(),
        initials: initials.to_string().into(),
        messages,
        conversations: 3,
        state: SummaryState::Done,
        bullets,
        chip,
        accent: None,
    };
    let mut d = CatchUpAllData::new(CatchUpPeriod::Day);
    d.model = Some("llama3.1".into());
    d.workspaces = vec![
        ws(
            "w1",
            "Northwind Studio",
            "N",
            47,
            WorkspaceChip::Reply(2),
            vec![
                bullet(
                    "Accent presets replace the free colour picker for v0.1.",
                    "#design-system",
                ),
                bullet(
                    "Release 0.1.0 is blocked on notarisation; Jonas retries tonight.",
                    "#releases",
                ),
            ],
        ),
        ws(
            "w2",
            "Fieldwork",
            "F",
            33,
            WorkspaceChip::Decision,
            vec![
                bullet(
                    "Survey launches Monday with the shorter 12-question form.",
                    "#research",
                ),
                bullet("Your interview slot is Wednesday 10:00.", "#interviews"),
            ],
        ),
        ws(
            "w3",
            "Open Source Club",
            "OS",
            6,
            WorkspaceChip::Quiet(6),
            vec![bullet("A new contributor guide draft is up.", "#general")],
        ),
    ];
    d.replies = vec![
        NeedsReply {
            key: key("w1"),
            workspace: "Northwind Studio".into(),
            conversation: cid("C1"),
            author: "Jonas Weber".into(),
            initials: "JW".into(),
            text: "Contrast check on the dark sidebar muted text?".into(),
            detail: "#design-system · Northwind Studio".into(),
        },
        NeedsReply {
            key: key("w1"),
            workspace: "Northwind Studio".into(),
            conversation: cid("D1"),
            author: "Priya Raman".into(),
            initials: "PR".into(),
            text: "Review the keymap PR before Friday".into(),
            detail: "Direct message · Northwind Studio".into(),
        },
    ];
    d.actions = ActionItems::Ready(vec![
        "Send muted-text contrast numbers today".into(),
        "Export tokens to the site".into(),
    ]);
    d.threads = vec![
        FollowedThread {
            key: key("w1"),
            root: domain::MessageId {
                conversation: cid("C1"),
                ts: ts("1700000000.000100"),
            },
            title: "Accent presets".into(),
            replies: 3,
            workspace: "Northwind Studio".into(),
        },
        FollowedThread {
            key: key("w1"),
            root: domain::MessageId {
                conversation: cid("C2"),
                ts: ts("1700000000.000200"),
            },
            title: "Notarisation retry".into(),
            replies: 5,
            workspace: "Northwind Studio".into(),
        },
    ];
    d.status = CatchUpStatus::Ready;
    if stage == "error" {
        for w in &mut d.workspaces {
            w.state = SummaryState::Skipped;
            w.bullets.clear();
            w.chip = WorkspaceChip::None;
        }
        d.actions = ActionItems::Omitted;
        d.status = CatchUpStatus::Problem(components::ai_problem::AiProblem::NotReachable {
            provider: "Ollama".into(),
            endpoint: "localhost:11434".into(),
        });
    }
    d
}

fn catch_up_all_capture(name: &str, stage: &'static str, height: f32) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let w = h.open_sized(880.0, height, move |_, app| {
            app.new(|cx| {
                components::catch_up_all::CatchUpAllView::new(catch_up_all_data(stage), cx)
            })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

/// A card per workspace with its chip, then Needs your reply, Your action
/// items and Threads you follow.
#[test]
fn catch_up_all_summaries() {
    catch_up_all_capture("catch_up_all_summaries", "summaries", 860.0);
}

/// The model server is not reachable: the error card, the cards without
/// summaries, and Needs your reply still listed.
#[test]
fn catch_up_all_error() {
    catch_up_all_capture("catch_up_all_error", "error", 720.0);
}

/// The Ask window (board AskAssistant): history, the model chip, a question
/// with its tool call trace, the cited answer and the question box.
fn ask_state() -> components::ask::AskState {
    use components::ask::*;
    let row = |name: &str, args: &str, result: &str| AskTraceRow {
        name: name.to_owned().into(),
        args: args.to_owned().into(),
        result: result.to_owned().into(),
        ok: true,
        write: None,
    };
    AskState {
        model: Some(AskModelInfo {
            label: "llama3.1 · Ollama".into(),
            local: true,
        }),
        turns: vec![AskTurn {
            question: "What did we decide about the theme format and who owns the follow-ups?"
                .into(),
            trace: vec![
                row("search_messages", "query=\"theme format\"", "3.2 KB"),
                row(
                    "read_thread",
                    "workspace=\"fake/W1\" conversation=\"C1\" ts=\"1700000000.000100\"",
                    "1.4 KB",
                ),
                row("list_channels", "workspace=\"fake/W1\"", "0.9 KB"),
            ],
            trace_summary: "Used 3 tools · 1.8 s".into(),
            limit_reached: false,
            answer: "Theme files keep the JSON shape, with the app's own colours in one object; overrides list only what changes [1].\nFor the first release the accent is one of five presets rather than a free picker [2].\nPriya documents personal overrides; Jonas wires the presets into Settings [2]."
                .into(),
            sources: vec![
                AskSourceChip {
                    number: 1,
                    label: "#design · 09:12".into(),
                },
                AskSourceChip {
                    number: 2,
                    label: "#design · 17:05".into(),
                },
            ],
            phase: AskPhase::Done,
        }],
        history: vec![
            AskHistoryEntry {
                id: 3,
                title: "Theme format decision and owners".into(),
                earlier: false,
            },
            AskHistoryEntry {
                id: 2,
                title: "Who is waiting on me?".into(),
                earlier: false,
            },
            AskHistoryEntry {
                id: 1,
                title: "Release blockers across workspaces".into(),
                earlier: true,
            },
        ],
        selected: Some(3),
        running: false,
        blocked: None,
        indexing: None,
    }
}

fn ask_capture(name: &str, state: components::ask::AskState) {
    for v in Variant::defaults(name) {
        let mut h = UiHarness::with_catalogs(v, &[parla::catalog()]).unwrap();
        let s = state.clone();
        let w = h.open_sized(880.0, 600.0, move |_, app| {
            app.new(|cx| {
                let mut view = components::ask::AskView::new(cx);
                view.set_state(s, cx);
                view
            })
        });
        let img = h.capture(w.into()).unwrap();
        assert_matches(SUITE, name, &v, &img, Tolerance::default());
    }
}

#[test]
fn ask_answer() {
    ask_capture("ask_answer", ask_state());
}

/// Ask while semantic search indexes (board ErrorStates f, "Search index
/// building"): the progress card with a bar per workspace, Pause and Ask
/// anyway in place of the question box.
#[test]
fn ask_indexing() {
    use components::index_progress::*;
    let mut s = ask_state();
    s.turns.clear();
    s.selected = None;
    s.indexing = Some(IndexProgress {
        model: "nomic-embed-text".into(),
        company: None,
        rows: vec![
            IndexRow {
                name: "Northwind Studio".into(),
                state: IndexRowState::Done,
                indexed: 20000,
            },
            IndexRow {
                name: "Fieldwork".into(),
                state: IndexRowState::Indexing(62),
                indexed: 7440,
            },
            IndexRow {
                name: "Open Source Club".into(),
                state: IndexRowState::Waiting,
                indexed: 0,
            },
        ],
        paused: false,
    });
    ask_capture("ask_indexing", s);
}

/// Ask when the model server is not reachable: the AI provider error card
/// in place of the answer.
#[test]
fn ask_error() {
    let mut s = ask_state();
    let t = &mut s.turns[0];
    t.trace.clear();
    t.trace_summary = "".into();
    t.answer = "".into();
    t.sources.clear();
    t.phase = components::ask::AskPhase::Failed(components::ai_problem::AiProblem::NotReachable {
        provider: "Ollama".into(),
        endpoint: "localhost:11434".into(),
    });
    ask_capture("ask_error", s);
}

/// Ask with a write waiting for the user: the follow-up's `send_message`
/// row tagged Write with a warning border, and the note pointing at the
/// confirmation window (board AskAssistant, "a write tool confirmation").
#[test]
fn ask_write_waiting() {
    use components::ask::*;
    let mut s = ask_state();
    s.turns.push(AskTurn {
        question: "Post a summary to #design".into(),
        trace: vec![AskTraceRow {
            name: "send_message".into(),
            args:
                "workspace=\"fake/W1\" conversation=\"C1\" text=\"Summary of the theme decisio…\""
                    .into(),
            result: "Waiting for you".into(),
            ok: true,
            write: Some(AskWrite::Waiting),
        }],
        trace_summary: "Using 1 tool…".into(),
        limit_reached: false,
        answer: "".into(),
        sources: Vec::new(),
        phase: AskPhase::Thinking,
    });
    s.running = true;
    ask_capture("ask_write_waiting", s);
}

#[test]
fn sidebar_width_min() {
    run("sidebar_width_min", || StageOptions {
        sidebar_width: Some(f32::from(themes::metrics::LAYOUT_SIDEBAR_MIN)),
        ..Default::default()
    });
}

#[test]
fn sidebar_width_max() {
    run("sidebar_width_max", || StageOptions {
        sidebar_width: Some(f32::from(themes::metrics::LAYOUT_SIDEBAR_MAX)),
        ..Default::default()
    });
}

#[test]
fn sidebar_collapsed() {
    run("sidebar_collapsed", || StageOptions {
        sidebar_collapsed: true,
        ..Default::default()
    });
}

#[test]
fn app_form_long_list() {
    run("app_form_long_list", || StageOptions {
        click_at: Some((480.0, 231.0)),
        ..StageOptions::default()
    });
}
