//! Globals and reload wiring: settings, themes and keymap hot reload.

use futures::StreamExt as _;
use gpui::{App, Global, KeyBinding};
use settings::{
    ChangedFile, ConfigPaths, KeymapBlock, ReloadOutcome, SettingsStore, WatchHandle, parse_keymap,
    resolve_bindings,
};
use themes::{ActiveTheme as _, Appearance, Theme, ThemeRegistry};

use crate::actions::{
    self, OpenKeymap, OpenSettings, OpenSettingsFile, Quit, ReloadConfig, ToggleMode,
};
use crate::toast::{ConfigBanner, WarningSource};

use crate::shortcuts::DEFAULT_KEYMAP;

/// Config paths plus the live watcher; one per app.
struct AppState {
    paths: ConfigPaths,
    _watch: Option<WatchHandle>,
}

impl Global for AppState {}

/// The `settings.json` path the app was initialised with (falls back to the
/// discovered path before `init`).
pub fn settings_path(cx: &App) -> std::path::PathBuf {
    match cx.try_global::<AppState>() {
        Some(state) => state.paths.settings.clone(),
        None => ConfigPaths::discover().settings,
    }
}

/// The config paths the app was initialised with; `None` before `init` (and
/// in tests without it), so nothing writes to the discovered folder then.
pub fn config_paths(cx: &App) -> Option<ConfigPaths> {
    cx.try_global::<AppState>().map(|s| s.paths.clone())
}

/// The currently active theme.
pub fn active_theme(cx: &App) -> &Theme {
    cx.theme()
}

/// Sets up globals, binds the keymap, registers actions and starts the config watcher.
pub fn init(cx: &mut App, paths: ConfigPaths) {
    init_with(cx, paths, true);
}

/// Like [`init`] but never starts the OS file watcher. Tests drive reloads
/// through [`handle_change`]; a real watcher thread would touch the GPUI test
/// executor and trip its scheduler checks.
pub fn init_without_watcher(cx: &mut App, paths: ConfigPaths) {
    init_with(cx, paths, false);
}

fn init_with(cx: &mut App, paths: ConfigPaths, watch_files: bool) {
    let _ = paths.ensure_exists();
    let store = SettingsStore::load(paths.clone());
    // Core catalogs join this list as their crates gain one; providers and
    // client plugins add theirs through their own crates.
    let mut catalogs = vec![components::catalog(), ::media::catalog(), crate::catalog()];
    catalogs.extend_from_slice(client_plugin_host::i18n::catalogs());
    i18n::gpui::init(cx, &catalogs, store.current().locale.pref());
    // The real app follows the OS "Increase contrast" switch; tests (no
    // watcher) stay independent of the machine they run on.
    if watch_files {
        themes::set_increase_contrast(cx, crate::platform::increase_contrast());
    }
    sync_explicit_themes(cx, &paths);
    themes::init(cx, store.current());
    cx.set_global(store);
    crate::settings_window::install_host(cx);
    // Semantic search's wake slot, off until indexing starts: stored
    // messages read one flag.
    cx.default_global::<crate::semantic_index::SemanticWake>();
    components::live_settings::init_ui_font(cx);
    // Real clock and live motion unless a harness installed its own first.
    if !cx.has_global::<components::NowGlobal>() {
        components::set_now(cx, std::sync::Arc::new(domain::SystemNow));
    }
    // A harness that installed its own motion keeps it; otherwise the
    // setting and the OS decide (spec section 9: nothing animates reduced).
    if !cx.has_global::<components::Motion>() {
        cx.set_global(MotionFollowsSettings);
        apply_reduce_motion(cx);
    }
    if !cx.has_global::<components::caret::CaretBlink>() {
        components::caret::set_caret_blink(cx, crate::platform::caret_blink());
    }
    cx.set_global(ConfigBanner::default());
    cx.observe_global::<ConfigBanner>(crate::update_toast::sync)
        .detach();
    cx.on_window_closed(crate::update_toast::window_closed)
        .detach();

    let registry = ThemeRegistry::global(cx);
    let theme_errors = themes::load_user_themes(&registry, &paths.themes_dir);
    let mut warnings: Vec<String> = theme_errors
        .iter()
        .map(|e| format!("{}: {}", e.path.display(), e.message))
        .collect();
    let current = cx.global::<SettingsStore>().current().clone();
    if let Some(w) = themes::apply(cx, &current) {
        warnings.push(w.to_string());
    }
    let error = cx.global::<SettingsStore>().last_error().cloned();
    {
        let banner = cx.global_mut::<ConfigBanner>();
        banner.set_error(error);
        banner.set_warnings(WarningSource::Theme, warnings);
    }
    theme_value_warnings(cx);
    bind_keymap(cx, &paths);
    register_actions(cx);
    // The real app shows the chosen App icon; tests leave the platform alone.
    if watch_files {
        crate::app_icon::init(cx);
    }

    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let watch = if watch_files {
        settings::watch(&paths, move |file| {
            let _ = tx.unbounded_send(file);
        })
        .ok()
    } else {
        None
    };
    cx.set_global(AppState {
        paths,
        _watch: watch,
    });
    cx.spawn(async move |cx| {
        while let Some(file) = rx.next().await {
            cx.update(|cx| handle_change(cx, file));
        }
    })
    .detach();
    if watch_files {
        watch_increase_contrast(cx);
    }
}

/// Marks that the motion mode is ours to set from the settings and the OS;
/// absent when a harness installed its own.
struct MotionFollowsSettings;

impl gpui::Global for MotionFollowsSettings {}

/// Sets the motion mode and GPUI's reduce-motion flag (animated images and
/// emoji, spinners) from the `reduce_motion` setting and the OS, and redraws
/// when it moved. A no-op when a harness owns the motion.
pub fn apply_reduce_motion(cx: &mut App) {
    if !cx.has_global::<MotionFollowsSettings>() {
        return;
    }
    let setting = cx
        .try_global::<SettingsStore>()
        .map(|store| store.current().reduce_motion)
        .unwrap_or_default();
    // Only System asks the OS; On and Off never touch the platform.
    let reduce = match setting {
        settings::ReduceMotion::System => crate::platform::reduce_motion(),
        settings::ReduceMotion::On => true,
        settings::ReduceMotion::Off => false,
    };
    components::set_motion(
        cx,
        if reduce {
            components::Motion::Frozen
        } else {
            components::Motion::Live
        },
    );
    cx.set_reduce_motion(reduce);
}

/// Re-reads "Increase contrast" each time the OS posts an accessibility
/// display change (no polling) and swaps the theme when it moved.
fn watch_increase_contrast(cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
    crate::platform::on_accessibility_display_change(move || {
        let _ = tx.unbounded_send(());
    });
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            let on = crate::platform::increase_contrast();
            cx.update(|cx| {
                increase_contrast_changed(cx, on);
                // The same notification covers "Reduce motion".
                apply_reduce_motion(cx);
            });
        }
    })
    .detach();
}

/// Which theme slots the user's `settings.json` sets (`theme.light`,
/// `theme.dark`); the commented template sets none. An unreadable file sets
/// none, like the defaults the store falls back to.
pub fn explicit_themes_in(text: &str) -> themes::ExplicitThemes {
    let value: serde_json::Value = serde_json_lenient::from_str(text).unwrap_or_default();
    let theme = value.get("theme");
    let set = |key: &str| {
        theme
            .and_then(|t| t.get(key))
            .is_some_and(|v| v.is_string())
    };
    themes::ExplicitThemes {
        light: set("light"),
        dark: set("dark"),
    }
}

/// Which font settings the user's `settings.json` sets: those win over the
/// theme's typography, even at the default value.
pub fn explicit_fonts_in(text: &str) -> themes::ExplicitFonts {
    let value: serde_json::Value = serde_json_lenient::from_str(text).unwrap_or_default();
    let set = |key: &str| value.get(key).is_some_and(|v| !v.is_null());
    themes::ExplicitFonts {
        ui_family: set("ui_font_family"),
        mono_family: set("buffer_font_family"),
        ui_size: set("ui_font_size"),
    }
}

/// Records which theme slots `settings.json` sets, for the high contrast swap,
/// and which fonts, for the theme's typography.
fn sync_explicit_themes(cx: &mut App, paths: &settings::ConfigPaths) {
    let text = std::fs::read_to_string(&paths.settings).unwrap_or_default();
    themes::set_explicit_themes(cx, explicit_themes_in(&text));
    themes::set_explicit_fonts(cx, explicit_fonts_in(&text));
}

/// Shows the bad values of the theme that was just applied.
fn theme_value_warnings(cx: &mut App) {
    let warnings = themes::value_warnings(cx);
    // Every window reports the appearance when it opens: no change, no rebuild.
    let banner = cx.global::<ConfigBanner>();
    if banner.warnings_of(WarningSource::ThemeValues) == warnings {
        return;
    }
    cx.global_mut::<ConfigBanner>()
        .set_warnings(WarningSource::ThemeValues, warnings);
}

/// The OS "Increase contrast" switch is now `on`: re-applies the theme (the
/// brand themes become Parla High Contrast) and redraws. A repeat is a no-op.
pub fn increase_contrast_changed(cx: &mut App, on: bool) {
    if themes::increase_contrast(cx) == on {
        return;
    }
    themes::set_increase_contrast(cx, on);
    let Some(store) = cx.try_global::<SettingsStore>() else {
        return;
    };
    let settings = store.current().clone();
    let _ = themes::apply(cx, &settings);
    theme_value_warnings(cx);
    cx.refresh_windows();
}

/// The OS appearance is now `appearance` (macOS going dark at sunset): with
/// the theme mode System, re-applies the theme and redraws. A repeat, such as
/// the report every window makes when it opens, is a no-op.
pub fn system_appearance_changed(cx: &mut App, appearance: gpui::WindowAppearance) {
    let settings = cx
        .try_global::<SettingsStore>()
        .map(|store| store.current().clone());
    match settings {
        Some(settings) => {
            themes::follow_appearance(cx, appearance, &settings);
            theme_value_warnings(cx);
        }
        // Before the settings exist only the recorded appearance moves.
        None => themes::set_system_appearance(cx, appearance),
    }
    // Auto follows the OS, also when the theme mode is fixed (then no theme
    // change re-runs the icon sync).
    crate::app_icon::sync(cx);
}

/// Makes the theme follow the OS appearance `window` reports (event-driven,
/// no polling). Every main window calls it; the observer lives with the window.
pub fn follow_system_appearance(window: &gpui::Window, cx: &mut App) {
    let _ = cx;
    window
        .observe_window_appearance(|window, cx| {
            system_appearance_changed(cx, window.appearance());
        })
        .detach();
}

/// Reloads the part of the config that `file` belongs to, then redraws.
pub fn handle_change(cx: &mut App, file: ChangedFile) {
    let paths = cx.global::<AppState>().paths.clone();
    // The source reloaded and its warnings; other sources keep theirs.
    let mut reloaded = None;
    match file {
        ChangedFile::Settings => {
            let outcome = cx.global_mut::<SettingsStore>().reload();
            // Setting or removing `theme.light`, `theme.dark` or a font with
            // the default value leaves the settings equal but moves the swap
            // or the theme's typography.
            let explicit = (themes::explicit_themes(cx), themes::explicit_fonts(cx));
            sync_explicit_themes(cx, &paths);
            let explicit_moved =
                explicit != (themes::explicit_themes(cx), themes::explicit_fonts(cx));
            if matches!(outcome, ReloadOutcome::Changed) {
                let settings = cx.global::<SettingsStore>().current().clone();
                i18n::gpui::set_pref(cx, settings.locale.pref());
                crate::log::set_level(settings.log.level);
                crate::crash::set_mode(settings.crash_reports);
                crate::tray::Tray::settings_changed(cx);
                crate::mcp_host::McpHost::sync(cx);
                crate::login_item::LoginItems::apply(cx);
                crate::link_handler::LinkHandlers::apply(cx);
                crate::updates::settings_changed(cx);
                apply_reduce_motion(cx);
                let warnings = themes::apply(cx, &settings)
                    .map(|w| w.to_string())
                    .into_iter()
                    .collect();
                reloaded = Some((WarningSource::Settings, warnings));
            } else if explicit_moved {
                let settings = cx.global::<SettingsStore>().current().clone();
                let _ = themes::apply(cx, &settings);
            }
        }
        ChangedFile::Theme(_) => {
            let registry = ThemeRegistry::global(cx);
            let mut warnings: Vec<String> = themes::load_user_themes(&registry, &paths.themes_dir)
                .iter()
                .map(|e| format!("{}: {}", e.path.display(), e.message))
                .collect();
            let settings = cx.global::<SettingsStore>().current().clone();
            if let Some(w) = themes::apply(cx, &settings) {
                warnings.push(w.to_string());
            }
            reloaded = Some((WarningSource::Theme, warnings));
        }
        ChangedFile::Keymap => reloaded = Some((WarningSource::Keymap, bind_keymap(cx, &paths))),
        ChangedFile::Workspace(_) => cx.global_mut::<SettingsStore>().note_workspace_changed(),
    }
    let error = cx.global::<SettingsStore>().last_error().cloned();
    let banner = cx.global_mut::<ConfigBanner>();
    banner.set_error(error);
    if let Some((source, warnings)) = reloaded {
        banner.set_warnings(source, warnings);
    }
    theme_value_warnings(cx);
    cx.refresh_windows();
}

/// The Keymap settings page wrote `text` to `keymap.json`: rebinds at once
/// (the file watcher reloads it again, harmlessly). Without the app state
/// (tests) only the live keymap text moves.
pub fn keymap_written(cx: &mut App, text: String) {
    if cx.try_global::<AppState>().is_some() {
        handle_change(cx, ChangedFile::Keymap);
    } else {
        cx.set_global(crate::shortcuts::LiveKeymap { user: text });
    }
}

/// Opens the Settings window (or focuses the open one), as `app::OpenSettings`
/// does. On-screen buttons call this directly: `App::dispatch_action` from a
/// click handler cannot reach the global handler, because the clicked window
/// is already being updated (GPUI logs "window not found" and drops it).
pub fn open_settings(cx: &mut App) {
    let Some(path) = cx
        .try_global::<AppState>()
        .map(|s| s.paths.settings.clone())
    else {
        return;
    };
    crate::settings_window::open_at(cx, path, env!("CARGO_PKG_VERSION"));
}

/// Opens the Settings window on `page`.
pub fn open_settings_page(cx: &mut App, page: crate::settings_window::Page) {
    let Some(path) = cx
        .try_global::<AppState>()
        .map(|s| s.paths.settings.clone())
    else {
        return;
    };
    crate::settings_window::open_on(cx, path, env!("CARGO_PKG_VERSION"), page);
}

/// The user keymap blocks of the last `keymap.json` that parsed.
struct LastGoodKeymap(Vec<KeymapBlock>);

impl gpui::Global for LastGoodKeymap {}

/// Rebinds default + user keymap. Returns formatted warnings for dropped bindings.
fn bind_keymap(cx: &mut App, paths: &ConfigPaths) -> Vec<String> {
    let mut warnings = Vec::new();
    let default_path = std::path::Path::new("default keymap");
    let default = parse_keymap(default_path, DEFAULT_KEYMAP).unwrap_or_default();
    // Only a missing file is an empty keymap; any other read error keeps the
    // last good bindings and warns, like a parse error.
    let read = match std::fs::read_to_string(&paths.keymap) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e.to_string()),
    };
    let (user_text, parsed) = match read {
        Ok(text) => {
            let parsed = parse_keymap(&paths.keymap, &text).map_err(|e| e.to_string());
            (text, parsed)
        }
        Err(e) => {
            // Keep what is live: the shortcuts page edits that text.
            let live = cx
                .try_global::<crate::shortcuts::LiveKeymap>()
                .map(|l| l.user.clone())
                .unwrap_or_default();
            (live, Err(format!("{}: {e}", paths.keymap.display())))
        }
    };
    let user: Vec<KeymapBlock> = match parsed {
        Ok(blocks) => blocks,
        Err(e) => {
            warnings.push(e);
            // Keep the last good bindings while the file does not parse.
            cx.try_global::<LastGoodKeymap>()
                .map(|g| g.0.clone())
                .unwrap_or_default()
        }
    };
    if warnings.is_empty() {
        cx.set_global(LastGoodKeymap(user.clone()));
    }
    cx.set_global(crate::shortcuts::LiveKeymap {
        user: user_text.clone(),
    });
    let (bindings, dropped) = resolve_bindings(&default, &user, &actions::is_known);
    let l = i18n::gpui::localizer(cx);
    warnings.extend(dropped.iter().map(|w| {
        match w {
            settings::KeymapWarning::BadContext {
                context,
                keystrokes,
            } => t!(
                l,
                "warning-keymap-bad-context",
                context = context,
                keystrokes = keystrokes
            )
            .into_owned(),
            w => t!(l, "warning-keymap", detail = format!("{w:?}")).into_owned(),
        }
    }));
    cx.clear_key_bindings();
    let mut keys = Vec::new();
    for b in bindings {
        let Ok(action) = cx.build_action(&b.action, None) else {
            continue;
        };
        // `resolve_bindings` already dropped bad contexts; never bind one globally.
        let predicate = match b.context.as_deref() {
            None => None,
            Some(c) => match gpui::KeyBindingContextPredicate::parse(c) {
                Ok(p) => Some(std::rc::Rc::new(p)),
                Err(_) => continue,
            },
        };
        match KeyBinding::load(&b.keystrokes, action, predicate, false, None, cx) {
            Ok(k) => keys.push(k),
            Err(_) => {
                warnings.push(
                    t!(
                        l,
                        "warning-keymap-bad-keystrokes",
                        keystrokes = &b.keystrokes
                    )
                    .into_owned(),
                );
            }
        }
    }
    cx.bind_keys(keys);
    components::bind_focus_keys(cx);
    warnings
}

fn register_actions(cx: &mut App) {
    // Links the component actions so the keymap can name them; bind_keymap rebinds.
    components::init(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &OpenSettings, cx| open_settings(cx));
    cx.on_action(|_: &OpenSettingsFile, cx| {
        let path = cx.global::<AppState>().paths.settings.clone();
        cx.open_with_system(&path);
    });
    cx.on_action(|_: &OpenKeymap, cx| {
        let path = cx.global::<AppState>().paths.keymap.clone();
        cx.open_with_system(&path);
    });
    cx.on_action(|_: &ReloadConfig, cx| {
        let paths = cx.global::<AppState>().paths.clone();
        handle_change(cx, ChangedFile::Settings);
        handle_change(cx, ChangedFile::Theme(paths.themes_dir));
        handle_change(cx, ChangedFile::Keymap);
    });
    cx.on_action(|_: &ToggleMode, cx| toggle_mode(cx));
    crate::menus::register_actions(cx);
    crate::root_view::register_actions(cx);
    cx.on_action(|_: &crate::actions::ToggleMute, cx| {
        crate::call_manager::CallManager::toggle_mute(cx)
    });
    cx.on_action(|_: &crate::actions::Leave, cx| crate::call_manager::CallManager::leave(cx));
    cx.on_action(|_: &crate::actions::ShowWindow, cx| {
        crate::call_manager::CallManager::show_window(cx)
    });
    cx.on_action(|_: &crate::actions::ToggleVideoWindow, cx| {
        crate::call_manager::CallManager::toggle_video_window(cx)
    });
    cx.on_action(|_: &crate::actions::ToggleKeepOnTop, cx| {
        crate::call_manager::CallManager::toggle_keep_on_top(cx)
    });
    cx.on_action(|_: &crate::actions::ToggleStageLayout, cx| {
        crate::call_manager::CallManager::toggle_stage_layout(cx)
    });
    cx.on_action(|_: &crate::actions::ShowMiniWindow, cx| {
        crate::call_manager::CallManager::show_mini_window(cx)
    });
}

/// Flips light/dark by editing `settings.json` in place so comments survive.
fn toggle_mode(cx: &mut App) {
    let path = cx.global::<AppState>().paths.settings.clone();
    let next = match cx.theme().appearance {
        Appearance::Dark => "light",
        Appearance::Light => "dark",
    };
    if settings::edit_file(&path, &["theme", "mode"], &format!("\"{next}\"")).unwrap_or(false) {
        handle_change(cx, ChangedFile::Settings);
    }
}
