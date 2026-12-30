//! The Rust metric constants must equal `docs/design/parla.tokens.json`, and every
//! token in those groups must have a constant (a new token fails until added).

use std::collections::BTreeSet;
use std::time::Duration;

use gpui::{FontWeight, Pixels, px};
use serde_json::Value;
use themes::metrics::*;

fn tokens() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../docs/design/parla.tokens.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("tokens file")).expect("tokens json")
}

fn group_keys(root: &Value, path: &[&str]) -> BTreeSet<String> {
    let mut v = root;
    for p in path {
        v = &v[*p];
    }
    v.as_object()
        .unwrap_or_else(|| panic!("{path:?} is not an object"))
        .keys()
        .filter(|k| !k.starts_with('$'))
        .cloned()
        .collect()
}

fn raw(root: &Value, path: &[&str], key: &str) -> Value {
    let mut v = root;
    for p in path {
        v = &v[*p];
    }
    v[key]["$value"].clone()
}

fn px_of(v: &Value) -> f32 {
    v.as_str()
        .and_then(|s| s.strip_suffix("px"))
        .unwrap_or_else(|| panic!("not a px value: {v}"))
        .parse()
        .unwrap()
}

fn check_px(group: &[&str], table: &[(&str, Pixels)]) {
    let root = tokens();
    let have: BTreeSet<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(
        group_keys(&root, group),
        have,
        "{group:?}: tokens and constants differ"
    );
    for (key, value) in table {
        assert_eq!(
            value.as_f32(),
            px_of(&raw(&root, group, key)),
            "{group:?}.{key}"
        );
    }
}

#[test]
fn space_matches_tokens() {
    check_px(
        &["space"],
        &[
            ("0", SPACE_0),
            ("1", SPACE_1),
            ("2", SPACE_2),
            ("3", SPACE_3),
            ("4", SPACE_4),
            ("5", SPACE_5),
            ("6", SPACE_6),
            ("7", SPACE_7),
            ("8", SPACE_8),
            ("9", SPACE_9),
            ("10", SPACE_10),
            ("11", SPACE_11),
            ("12", SPACE_12),
        ],
    );
}

#[test]
fn radius_matches_tokens() {
    check_px(
        &["radius"],
        &[
            ("xs", radius_xs()),
            ("2xs", radius_2xs()),
            ("chrome", radius_chrome()),
            ("sm", radius_sm()),
            ("md", radius_md()),
            ("lg", radius_lg()),
            ("xl", radius_xl()),
            ("2xl", radius_2xl()),
            ("full", radius_full()),
            ("avatar", radius_avatar()),
            ("floating", radius_floating()),
            ("tile", radius_tile()),
            ("control-lg", radius_control_lg()),
        ],
    );
}

#[test]
fn border_width_matches_tokens() {
    check_px(
        &["border", "width"],
        &[
            ("hairline", border_width_hairline()),
            ("strong", border_width_strong()),
            ("quote", border_width_quote()),
            ("accent", border_width_accent()),
        ],
    );
}

#[test]
fn font_size_matches_tokens() {
    check_px(
        &["font", "size"],
        &[
            ("3xs", font_size_3xs()),
            ("2xs", font_size_2xs()),
            ("xs", font_size_xs()),
            ("sm", font_size_sm()),
            ("md", font_size_md()),
            ("lg", font_size_lg()),
            ("xl", font_size_xl()),
            ("2xl", font_size_2xl()),
            ("3xl", font_size_3xl()),
            ("4xl", font_size_4xl()),
            ("5xl", font_size_5xl()),
            ("title", font_size_title()),
            ("wordmark", font_size_wordmark()),
            ("display", font_size_display()),
            ("6xl", font_size_6xl()),
        ],
    );
}

#[test]
fn line_height_matches_tokens() {
    let root = tokens();
    let table = [
        ("body", line_height_body()),
        ("message", line_height_message()),
        ("code", line_height_code()),
        ("display", line_height_display()),
        ("heading", line_height_heading()),
        ("tight", line_height_tight()),
    ];
    assert_eq!(
        group_keys(&root, &["font", "line-height"]),
        table.iter().map(|(k, _)| (*k).to_string()).collect()
    );
    for (key, value) in table {
        let token = raw(&root, &["font", "line-height"], key).as_f64().unwrap();
        assert_eq!(value, token as f32, "font.line-height.{key}");
    }
}

#[test]
fn icon_size_matches_tokens() {
    check_px(
        &["icon-size"],
        &[
            ("sm", ICON_SIZE_SM),
            ("base", ICON_SIZE_BASE),
            ("md", ICON_SIZE_MD),
            ("lg", ICON_SIZE_LG),
            ("xl", ICON_SIZE_XL),
            ("2xl", ICON_SIZE_2XL),
        ],
    );
}

#[test]
fn layout_matches_tokens() {
    check_px(
        &["layout"],
        &[
            ("titlebar", layout_titlebar()),
            ("rail", layout_rail()),
            ("sidebar", layout_sidebar()),
            ("sidebar-min", LAYOUT_SIDEBAR_MIN),
            ("sidebar-max", LAYOUT_SIDEBAR_MAX),
            ("sidebar-collapse", LAYOUT_SIDEBAR_COLLAPSE),
            ("detail-panel", layout_detail_panel()),
            ("detail-panel-min", LAYOUT_DETAIL_PANEL_MIN),
            ("detail-panel-max", LAYOUT_DETAIL_PANEL_MAX),
            ("lock-text", LAYOUT_LOCK_TEXT),
            ("composer-min", LAYOUT_COMPOSER_MIN),
            ("row-compact", layout_row_compact()),
            ("row-cozy", layout_row_cozy()),
            ("code-head", LAYOUT_CODE_HEAD),
            ("code-max-w", LAYOUT_CODE_MAX_W),
            ("canvas-max-w", LAYOUT_CANVAS_MAX_W),
            ("code-gutter", LAYOUT_CODE_GUTTER),
            ("code-fade", LAYOUT_CODE_FADE),
            ("list-column-w", LAYOUT_LIST_COLUMN_W),
            ("list-filter-w", LAYOUT_LIST_FILTER_W),
            ("paste-preview-h", LAYOUT_PASTE_PREVIEW_H),
            ("titlebar-button", LAYOUT_TITLEBAR_BUTTON),
            ("titlebar-search", LAYOUT_TITLEBAR_SEARCH),
            ("titlebar-search-min", LAYOUT_TITLEBAR_SEARCH_MIN),
            ("titlebar-lights", LAYOUT_TITLEBAR_LIGHTS),
            ("msg-pad-cozy", LAYOUT_MSG_PAD_COZY),
            ("msg-avatar", LAYOUT_MSG_AVATAR),
            ("sidebar-header", LAYOUT_SIDEBAR_HEADER),
            ("sidebar-search", LAYOUT_SIDEBAR_SEARCH),
            ("rail-tile", LAYOUT_RAIL_TILE),
            ("rail-control", LAYOUT_RAIL_CONTROL),
            ("logo-mark", LAYOUT_LOGO_MARK),
            ("logo-about", LAYOUT_LOGO_ABOUT),
            ("header", LAYOUT_HEADER),
            ("header-action", LAYOUT_HEADER_ACTION),
            ("header-dm", LAYOUT_HEADER_DM),
            ("avatar-md", LAYOUT_AVATAR_MD),
            ("dialog-message", LAYOUT_DIALOG_MESSAGE),
            ("msg-pad-thread-root", LAYOUT_MSG_PAD_THREAD_ROOT),
            ("mac-top-inset", LAYOUT_MAC_TOP_INSET),
            ("menu-row", LAYOUT_MENU_ROW),
            ("avatar-sm", LAYOUT_AVATAR_SM),
            ("avatar-xs", LAYOUT_AVATAR_XS),
            ("avatar-2xs", LAYOUT_AVATAR_2XS),
            ("avatar-thread", LAYOUT_AVATAR_THREAD),
            ("search-field", LAYOUT_SEARCH_FIELD),
            ("filter-button", LAYOUT_FILTER_BUTTON),
            ("filter-button-max", LAYOUT_FILTER_BUTTON_MAX),
            ("group-header", LAYOUT_GROUP_HEADER),
            ("selection-ring", LAYOUT_SELECTION_RING),
            ("timeline-min", LAYOUT_TIMELINE_MIN),
            ("split-min-height", LAYOUT_SPLIT_MIN_HEIGHT),
            ("context-pane-min", LAYOUT_CONTEXT_PANE_MIN),
            ("pane-default", LAYOUT_PANE_DEFAULT),
            ("pane-main-min", LAYOUT_PANE_MAIN_MIN),
            ("pane-min", LAYOUT_PANE_MIN),
            ("pane-max", LAYOUT_PANE_MAX),
            ("pane-stack", LAYOUT_PANE_STACK),
            ("avatar-lg", LAYOUT_AVATAR_LG),
            ("avatar-card", LAYOUT_AVATAR_CARD),
            ("empty-tile", LAYOUT_EMPTY_TILE),
            ("suggestion-tile", LAYOUT_SUGGESTION_TILE),
            ("avatar-ring", LAYOUT_AVATAR_RING),
            ("people-panel", LAYOUT_PEOPLE_PANEL),
            ("later-aside", LAYOUT_LATER_ASIDE),
            ("preset-row", LAYOUT_PRESET_ROW),
            ("icon-button-sm", LAYOUT_ICON_BUTTON_SM),
            ("command-name", LAYOUT_COMMAND_NAME),
            ("indicator-dot", LAYOUT_INDICATOR_DOT),
            ("workspace-badge", LAYOUT_WORKSPACE_BADGE),
            ("accent-swatch", LAYOUT_ACCENT_SWATCH),
            ("sign-in-top", LAYOUT_SIGN_IN_TOP),
            ("sign-in-header", LAYOUT_SIGN_IN_HEADER),
            ("sign-in-aside", LAYOUT_SIGN_IN_ASIDE),
            ("manual-aside", LAYOUT_MANUAL_ASIDE),
            ("sign-in-note", LAYOUT_SIGN_IN_NOTE),
            ("dialog-top", LAYOUT_DIALOG_TOP),
            ("chart-height", LAYOUT_CHART_HEIGHT),
            ("media-width", LAYOUT_MEDIA_WIDTH),
            ("skeleton-image-width", LAYOUT_SKELETON_IMAGE_WIDTH),
            ("skeleton-image-height", LAYOUT_SKELETON_IMAGE_HEIGHT),
            ("media-height", LAYOUT_MEDIA_HEIGHT),
            ("media-placeholder-width", LAYOUT_MEDIA_PLACEHOLDER_WIDTH),
            ("media-placeholder-height", LAYOUT_MEDIA_PLACEHOLDER_HEIGHT),
            ("list-marker-width", LAYOUT_LIST_MARKER_WIDTH),
            ("rail-pin-icon", LAYOUT_RAIL_PIN_ICON),
            ("presence-size", LAYOUT_PRESENCE_SIZE),
            ("rail-badge-size", LAYOUT_RAIL_BADGE_SIZE),
            ("rail-state-size", LAYOUT_RAIL_STATE_SIZE),
            ("rail-pause-bar-width", LAYOUT_RAIL_PAUSE_BAR_WIDTH),
            ("rail-pause-bar-height", LAYOUT_RAIL_PAUSE_BAR_HEIGHT),
            ("rail-button-size", LAYOUT_RAIL_BUTTON_SIZE),
            ("clip-volume", LAYOUT_CLIP_VOLUME),
            ("slash-row", LAYOUT_SLASH_ROW),
            ("upload-chip", LAYOUT_UPLOAD_CHIP),
            ("file-badge-width", LAYOUT_FILE_BADGE_WIDTH),
            ("file-badge-height", LAYOUT_FILE_BADGE_HEIGHT),
            ("emoji-picker", LAYOUT_EMOJI_PICKER),
            ("emoji-cell", LAYOUT_EMOJI_CELL),
            ("icon-tile", LAYOUT_ICON_TILE),
            ("skin-swatch", LAYOUT_SKIN_SWATCH),
            ("emoji-preview", LAYOUT_EMOJI_PREVIEW),
            ("cell-ring", LAYOUT_CELL_RING),
            ("clip-width", LAYOUT_CLIP_WIDTH),
            ("clip-height", LAYOUT_CLIP_HEIGHT),
            ("clip-thumb-width", LAYOUT_CLIP_THUMB_WIDTH),
            ("clip-thumb-height", LAYOUT_CLIP_THUMB_HEIGHT),
            ("rec-dot", LAYOUT_REC_DOT),
            ("wave-bar", LAYOUT_WAVE_BAR),
            ("caret", LAYOUT_CARET),
            ("field-xs", LAYOUT_FIELD_XS),
            ("field-sm", LAYOUT_FIELD_SM),
            ("field-md", LAYOUT_FIELD_MD),
            ("input-min", LAYOUT_INPUT_MIN),
            ("text-area-min", LAYOUT_TEXT_AREA_MIN),
            ("header-info-max", LAYOUT_HEADER_INFO_MAX),
            ("tab-height", LAYOUT_TAB_HEIGHT),
            ("header-total", LAYOUT_HEADER_TOTAL),
            ("details-tab-height", LAYOUT_DETAILS_TAB_HEIGHT),
            ("member-row", LAYOUT_MEMBER_ROW),
            ("setting-row", LAYOUT_SETTING_ROW),
            ("popover-sm", LAYOUT_POPOVER_SM),
            ("popover-md", LAYOUT_POPOVER_MD),
            ("menu-row-lg", LAYOUT_MENU_ROW_LG),
            ("popover-send-later", LAYOUT_POPOVER_SEND_LATER),
            ("composer-read-only", LAYOUT_COMPOSER_READ_ONLY),
            ("popover-lg", LAYOUT_POPOVER_LG),
            ("toast-width", LAYOUT_TOAST_WIDTH),
            ("popover-max-height", LAYOUT_POPOVER_MAX_HEIGHT),
            ("dialog-sm", LAYOUT_DIALOG_SM),
            ("call-card-max", LAYOUT_CALL_CARD_MAX),
            ("call-title-min", LAYOUT_CALL_TITLE_MIN),
            ("attachment-tile-width", LAYOUT_ATTACHMENT_TILE_WIDTH),
            ("attachment-tile-height", LAYOUT_ATTACHMENT_TILE_HEIGHT),
            ("video-tile", LAYOUT_VIDEO_TILE),
            ("video-tile-width", LAYOUT_VIDEO_TILE_WIDTH),
            ("video-stage", LAYOUT_VIDEO_STAGE),
            ("video-stage-max", LAYOUT_VIDEO_STAGE_MAX),
            ("video-strip-width", LAYOUT_VIDEO_STRIP_WIDTH),
            ("video-strip-height", LAYOUT_VIDEO_STRIP_HEIGHT),
            ("video-screen-min", LAYOUT_VIDEO_SCREEN_MIN),
            ("video-narrow-width", LAYOUT_VIDEO_NARROW_WIDTH),
            ("call-window-width", LAYOUT_CALL_WINDOW_WIDTH),
            ("call-window-height", LAYOUT_CALL_WINDOW_HEIGHT),
            ("call-window-min-width", LAYOUT_CALL_WINDOW_MIN_WIDTH),
            ("call-window-min-height", LAYOUT_CALL_WINDOW_MIN_HEIGHT),
            ("call-bar-height", LAYOUT_CALL_BAR_HEIGHT),
            ("call-pending-height", LAYOUT_CALL_PENDING_HEIGHT),
            ("call-button", LAYOUT_CALL_BUTTON),
            ("call-tile", LAYOUT_CALL_TILE),
            ("call-control", LAYOUT_CALL_CONTROL),
            ("call-mini-width", LAYOUT_CALL_MINI_WIDTH),
            ("call-mini-height", LAYOUT_CALL_MINI_HEIGHT),
            ("call-mini-bar-height", LAYOUT_CALL_MINI_BAR_HEIGHT),
            ("call-pill-height", LAYOUT_CALL_PILL_HEIGHT),
            ("call-pill-button", LAYOUT_CALL_PILL_BUTTON),
            ("call-pill-panel", LAYOUT_CALL_PILL_PANEL),
            ("call-pill-row", LAYOUT_CALL_PILL_ROW),
            ("call-pill-control", LAYOUT_CALL_PILL_CONTROL),
            ("call-pill-max", LAYOUT_CALL_PILL_MAX),
            ("call-pill-few", LAYOUT_CALL_PILL_FEW),
            ("call-pill-compact", LAYOUT_CALL_PILL_COMPACT),
            ("call-pill-min", LAYOUT_CALL_PILL_MIN),
            ("call-pill-row-narrow", LAYOUT_CALL_PILL_ROW_NARROW),
            ("call-pill-tight", LAYOUT_CALL_PILL_TIGHT),
            ("dialog-md", LAYOUT_DIALOG_MD),
            ("dialog-status", LAYOUT_DIALOG_STATUS),
            ("dialog-lg", LAYOUT_DIALOG_LG),
            ("field-lg", LAYOUT_FIELD_LG),
            ("profile-cover", LAYOUT_PROFILE_COVER),
            ("sign-in-width", LAYOUT_SIGN_IN_WIDTH),
            ("sign-in-content-max", LAYOUT_SIGN_IN_CONTENT_MAX),
            ("sign-in-height", LAYOUT_SIGN_IN_HEIGHT),
            ("window-width", LAYOUT_WINDOW_WIDTH),
            ("window-height", LAYOUT_WINDOW_HEIGHT),
            ("window-popout-height", LAYOUT_WINDOW_POPOUT_HEIGHT),
            ("window-popout-width", LAYOUT_WINDOW_POPOUT_WIDTH),
            ("window-plugin-width", LAYOUT_WINDOW_PLUGIN_WIDTH),
            ("window-plugin-height", LAYOUT_WINDOW_PLUGIN_HEIGHT),
            ("window-about-width", LAYOUT_WINDOW_ABOUT_WIDTH),
            ("window-about-height", LAYOUT_WINDOW_ABOUT_HEIGHT),
            ("window-media-width", LAYOUT_WINDOW_MEDIA_WIDTH),
            ("window-media-height", LAYOUT_WINDOW_MEDIA_HEIGHT),
            ("window-media-min-width", LAYOUT_WINDOW_MEDIA_MIN_WIDTH),
            ("window-media-min-height", LAYOUT_WINDOW_MEDIA_MIN_HEIGHT),
            ("media-viewer-header", LAYOUT_MEDIA_VIEWER_HEADER),
            ("media-viewer-footer", LAYOUT_MEDIA_VIEWER_FOOTER),
            ("media-viewer-thumb-width", LAYOUT_MEDIA_VIEWER_THUMB_WIDTH),
            (
                "media-viewer-thumb-height",
                LAYOUT_MEDIA_VIEWER_THUMB_HEIGHT,
            ),
            ("media-viewer-nav", LAYOUT_MEDIA_VIEWER_NAV),
            ("media-viewer-zoom-label", LAYOUT_MEDIA_VIEWER_ZOOM_LABEL),
            ("media-viewer-meta", LAYOUT_MEDIA_VIEWER_META),
            ("media-viewer-card", LAYOUT_MEDIA_VIEWER_CARD),
            ("code-viewer-toolbar", LAYOUT_CODE_VIEWER_TOOLBAR),
            ("code-viewer-line", LAYOUT_CODE_VIEWER_LINE),
            ("code-viewer-gutter", LAYOUT_CODE_VIEWER_GUTTER),
            ("code-viewer-status", LAYOUT_CODE_VIEWER_STATUS),
            ("code-viewer-find-input", LAYOUT_CODE_VIEWER_FIND_INPUT),
            ("code-viewer-find-count", LAYOUT_CODE_VIEWER_FIND_COUNT),
            ("code-viewer-narrow", LAYOUT_CODE_VIEWER_NARROW),
            ("window-audit-width", LAYOUT_WINDOW_AUDIT_WIDTH),
            ("window-audit-height", LAYOUT_WINDOW_AUDIT_HEIGHT),
            ("window-confirm-min-width", LAYOUT_WINDOW_CONFIRM_MIN_WIDTH),
            (
                "window-confirm-min-height",
                LAYOUT_WINDOW_CONFIRM_MIN_HEIGHT,
            ),
            ("window-confirm-height", LAYOUT_WINDOW_CONFIRM_HEIGHT),
            ("confirm-label", LAYOUT_CONFIRM_LABEL),
            ("signature-bar", LAYOUT_SIGNATURE_BAR),
            ("card-stripe", LAYOUT_CARD_STRIPE),
            ("load-state-height", LAYOUT_LOAD_STATE_HEIGHT),
            ("stepper-segment", LAYOUT_STEPPER_SEGMENT),
            ("stepper-segment-active", LAYOUT_STEPPER_SEGMENT_ACTIVE),
            ("code-cell-width", LAYOUT_CODE_CELL_W),
            ("code-cell-height", LAYOUT_CODE_CELL_H),
            ("code-dash-width", LAYOUT_CODE_DASH_W),
            ("code-dash-height", LAYOUT_CODE_DASH_H),
            ("compact-pad", LAYOUT_COMPACT_PAD),
            ("inline-gap", LAYOUT_INLINE_GAP),
            ("tight-gap", LAYOUT_TIGHT_GAP),
            ("welcome-inset", LAYOUT_WELCOME_INSET),
            ("welcome-inset-end", LAYOUT_WELCOME_INSET_END),
            ("welcome-gap", LAYOUT_WELCOME_GAP),
            ("welcome-card-pad", LAYOUT_WELCOME_CARD_PAD),
            ("welcome-card-gap", LAYOUT_WELCOME_CARD_GAP),
            ("welcome-signature-width", LAYOUT_WELCOME_SIGNATURE_WIDTH),
            ("button-lg", LAYOUT_BUTTON_LG),
            ("workspace-logo", LAYOUT_WORKSPACE_LOGO),
            ("selection-halo", LAYOUT_SELECTION_HALO),
            ("first-sync-width", LAYOUT_FIRST_SYNC_WIDTH),
            ("sync-step-icon", LAYOUT_SYNC_STEP_ICON),
            ("sync-logo", LAYOUT_SYNC_LOGO),
            ("tour-spotlight-height", LAYOUT_TOUR_SPOTLIGHT_HEIGHT),
            ("tour-radius", LAYOUT_TOUR_RADIUS),
            ("tour-caret", LAYOUT_TOUR_CARET),
            ("tour-dot", LAYOUT_TOUR_DOT),
            ("tour-dot-active", LAYOUT_TOUR_DOT_ACTIVE),
            ("coach-pad", LAYOUT_COACH_PAD),
            ("coach-pad-bottom", LAYOUT_COACH_PAD_BOTTOM),
            ("coach-width", LAYOUT_COACH_WIDTH),
            ("coach-height", LAYOUT_COACH_HEIGHT),
            ("switcher-width", LAYOUT_SWITCHER_WIDTH),
            ("sheet-width", LAYOUT_SHEET_WIDTH),
            ("sheet-search", LAYOUT_SHEET_SEARCH),
            ("switcher-top", LAYOUT_SWITCHER_TOP),
            ("switcher-input-height", LAYOUT_SWITCHER_INPUT_HEIGHT),
            ("popout-header", LAYOUT_POPOUT_HEADER),
            ("column-wide", LAYOUT_COLUMN_WIDE),
            ("center-min", LAYOUT_CENTER_MIN),
            ("window-min-width", LAYOUT_WINDOW_MIN_WIDTH),
            ("window-min-height", LAYOUT_WINDOW_MIN_HEIGHT),
            ("sign-in-min-width", LAYOUT_SIGN_IN_MIN_WIDTH),
            ("sign-in-min-height", LAYOUT_SIGN_IN_MIN_HEIGHT),
            ("window-about-min-width", LAYOUT_WINDOW_ABOUT_MIN_WIDTH),
            ("window-about-min-height", LAYOUT_WINDOW_ABOUT_MIN_HEIGHT),
            ("window-popout-min-width", LAYOUT_WINDOW_POPOUT_MIN_WIDTH),
            ("window-popout-min-height", LAYOUT_WINDOW_POPOUT_MIN_HEIGHT),
            ("window-audit-min-width", LAYOUT_WINDOW_AUDIT_MIN_WIDTH),
            ("window-audit-min-height", LAYOUT_WINDOW_AUDIT_MIN_HEIGHT),
            ("window-ask-width", LAYOUT_WINDOW_ASK_WIDTH),
            ("window-ask-height", LAYOUT_WINDOW_ASK_HEIGHT),
            ("window-ask-min-width", LAYOUT_WINDOW_ASK_MIN_WIDTH),
            ("window-ask-min-height", LAYOUT_WINDOW_ASK_MIN_HEIGHT),
            ("ask-history", LAYOUT_ASK_HISTORY),
            ("ask-column", LAYOUT_ASK_COLUMN),
            ("collection-column", LAYOUT_COLLECTION_COLUMN),
            ("window-settings-width", LAYOUT_WINDOW_SETTINGS_WIDTH),
            ("window-settings-height", LAYOUT_WINDOW_SETTINGS_HEIGHT),
            (
                "window-settings-min-width",
                LAYOUT_WINDOW_SETTINGS_MIN_WIDTH,
            ),
            (
                "window-settings-min-height",
                LAYOUT_WINDOW_SETTINGS_MIN_HEIGHT,
            ),
            ("settings-header", LAYOUT_SETTINGS_HEADER),
            ("settings-nav", LAYOUT_SETTINGS_NAV),
            ("settings-label", LAYOUT_SETTINGS_LABEL),
            ("settings-row-label-min", LAYOUT_SETTINGS_ROW_LABEL_MIN),
            ("settings-notify-column", LAYOUT_SETTINGS_NOTIFY_COLUMN),
            ("settings-sound-name", LAYOUT_SETTINGS_SOUND_NAME),
            ("settings-content-max", LAYOUT_SETTINGS_CONTENT_MAX),
            ("settings-inset", LAYOUT_SETTINGS_INSET),
            ("segment-pad", LAYOUT_SEGMENT_PAD),
            ("settings-search-width", LAYOUT_SETTINGS_SEARCH_WIDTH),
            ("settings-search-height", LAYOUT_SETTINGS_SEARCH_HEIGHT),
            ("settings-section-pad", LAYOUT_SETTINGS_SECTION_PAD),
            ("settings-preview", LAYOUT_SETTINGS_PREVIEW),
            ("settings-preview-window", LAYOUT_SETTINGS_PREVIEW_WINDOW),
            ("settings-preview-sidebar", LAYOUT_SETTINGS_PREVIEW_SIDEBAR),
            ("theme-editor-groups", LAYOUT_THEME_EDITOR_GROUPS),
            ("theme-editor-aside", LAYOUT_THEME_EDITOR_ASIDE),
            ("theme-editor-preview", LAYOUT_THEME_EDITOR_PREVIEW),
            ("theme-editor-hex", LAYOUT_THEME_EDITOR_HEX),
            ("theme-editor-contrast", LAYOUT_THEME_EDITOR_CONTRAST),
            ("plugin-browser-nav", LAYOUT_PLUGIN_BROWSER_NAV),
            ("plugin-card-min", LAYOUT_PLUGIN_CARD_MIN),
            ("plugin-card-tile", LAYOUT_PLUGIN_CARD_TILE),
            ("settings-slider-width", LAYOUT_SETTINGS_SLIDER_WIDTH),
            ("settings-menu-strip", LAYOUT_SETTINGS_MENU_STRIP),
            (
                "settings-keymap-table-max",
                LAYOUT_SETTINGS_KEYMAP_TABLE_MAX,
            ),
            ("switch-width", LAYOUT_SWITCH_WIDTH),
            ("day-tile", LAYOUT_DAY_TILE),
            ("stepper-value", LAYOUT_STEPPER_VALUE),
            ("status-pill", LAYOUT_STATUS_PILL),
            ("theme-card-width", LAYOUT_THEME_CARD_WIDTH),
            ("theme-preview-height", LAYOUT_THEME_PREVIEW_HEIGHT),
            ("theme-preview-sidebar", LAYOUT_THEME_PREVIEW_SIDEBAR),
            ("density-card-width", LAYOUT_DENSITY_CARD_WIDTH),
            ("time-field-width", LAYOUT_TIME_FIELD_WIDTH),
            ("edit-border", LAYOUT_EDIT_BORDER),
            ("scheduled-time", LAYOUT_SCHEDULED_TIME),
            ("dialog-plugin-install", LAYOUT_DIALOG_PLUGIN_INSTALL),
            ("plugin-manifest", LAYOUT_PLUGIN_MANIFEST),
            ("plugin-install-icon", LAYOUT_PLUGIN_INSTALL_ICON),
            ("audit-column-time", LAYOUT_AUDIT_COLUMN_TIME),
            ("audit-column-client", LAYOUT_AUDIT_COLUMN_CLIENT),
            ("audit-column-tool", LAYOUT_AUDIT_COLUMN_TOOL),
            ("audit-column-workspace", LAYOUT_AUDIT_COLUMN_WORKSPACE),
            ("audit-column-decision", LAYOUT_AUDIT_COLUMN_DECISION),
            ("audit-column-duration", LAYOUT_AUDIT_COLUMN_DURATION),
            ("call-helper-width", LAYOUT_CALL_HELPER_WIDTH),
            ("call-helper-height", LAYOUT_CALL_HELPER_HEIGHT),
        ],
    );
}

#[test]
fn font_weight_matches_tokens() {
    let root = tokens();
    let table: &[(&str, FontWeight)] = &[
        ("regular", font_weight_regular()),
        ("medium", font_weight_medium()),
        ("semibold", font_weight_semibold()),
        ("bold", font_weight_bold()),
    ];
    let have: BTreeSet<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(group_keys(&root, &["font", "weight"]), have);
    for (key, w) in table {
        let v = raw(&root, &["font", "weight"], key).as_f64().unwrap() as f32;
        assert_eq!(w.0, v, "font.weight.{key}");
    }
}

#[test]
fn easings_match_tokens() {
    let root = tokens();
    let table: &[(&str, [f32; 4])] = &[
        ("standard", EASING_STANDARD),
        ("exit", EASING_EXIT),
        ("pop", EASING_POP),
    ];
    let path = ["motion", "easing"];
    let have: BTreeSet<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(group_keys(&root, &path), have);
    for (key, points) in table {
        let v = raw(&root, &path, key);
        let got: Vec<f32> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_f64().unwrap() as f32)
            .collect();
        assert_eq!(&got[..], &points[..], "motion.easing.{key}");
    }
}

#[test]
fn cubic_bezier_runs_from_zero_to_one_along_its_curve() {
    for e in [EASING_STANDARD, EASING_EXIT] {
        assert!(cubic_bezier(e, 0.0).abs() < 1e-4);
        assert!((cubic_bezier(e, 1.0) - 1.0).abs() < 1e-4);
        let mut last = 0.0;
        for i in 0..=20 {
            let y = cubic_bezier(e, i as f32 / 20.0);
            assert!(y >= last - 1e-4, "monotonic");
            last = y;
        }
    }
    // Standard starts fast, exit starts slow.
    assert!(cubic_bezier(EASING_STANDARD, 0.25) > 0.25);
    assert!(cubic_bezier(EASING_EXIT, 0.25) < 0.25);
    // The linear curve is the identity.
    assert!((cubic_bezier([0.0, 0.0, 1.0, 1.0], 0.3) - 0.3).abs() < 1e-3);
}

#[test]
fn pop_overshoots_a_little_and_settles_at_one() {
    assert!(cubic_bezier(EASING_POP, 0.0).abs() < 1e-4);
    assert!((cubic_bezier(EASING_POP, 1.0) - 1.0).abs() < 1e-4);
    let peak = (0..=100)
        .map(|i| cubic_bezier(EASING_POP, i as f32 / 100.0))
        .fold(0.0_f32, f32::max);
    assert!(peak > 1.05 && peak < 1.15, "peak {peak}");
}

#[test]
fn durations_match_tokens() {
    let root = tokens();
    let table: &[(&str, Duration)] = &[
        ("fast", DURATION_FAST),
        ("base", DURATION_BASE),
        ("slow", DURATION_SLOW),
        ("feedback", DURATION_FEEDBACK),
        ("spinner-delay", DURATION_SPINNER_DELAY),
        ("spinner-turn", DURATION_SPINNER_TURN),
        ("typing-pulse", DURATION_TYPING_PULSE),
    ];
    let path = ["motion", "duration"];
    let have: BTreeSet<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(group_keys(&root, &path), have);
    for (key, d) in table {
        let v = raw(&root, &path, key);
        let ms: u64 = v
            .as_str()
            .unwrap()
            .strip_suffix("ms")
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(*d, Duration::from_millis(ms), "motion.duration.{key}");
    }
}

#[test]
fn typing_fade_matches_tokens() {
    let v = raw(&tokens(), &["motion"], "typing-fade").as_f64().unwrap();
    assert_eq!(TYPING_FADE, v as f32);
}

#[test]
fn px_const_context_works() {
    assert_eq!(SPACE_4, px(8.0));
}

#[test]
fn header_total_is_the_strip_plus_the_tab_row() {
    assert_eq!(LAYOUT_HEADER_TOTAL, LAYOUT_HEADER + LAYOUT_TAB_HEIGHT);
}

#[test]
fn shares_match_tokens() {
    let root = tokens();
    let v = raw(&root, &["share"], "popup-height").as_f64().unwrap() as f32;
    assert_eq!(SHARE_POPUP_HEIGHT, v, "share.popup-height");
}

/// A border takes room even when the rows alone would just fit.
#[test]
fn ruled_rows_counts_the_border_when_the_rows_fit_exactly() {
    // 18 px text draws a 29 px line box.
    assert_eq!(ruled_rows(px(29.0), &[px(18.0)], px(1.0)), px(30.0));
    assert_eq!(ruled_rows(px(30.0), &[px(18.0)], px(2.0)), px(31.0));
    assert_eq!(ruled_rows(px(32.0), &[px(18.0)], px(2.0)), px(32.0));
}
