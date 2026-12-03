//! Plugin safe mode: a plugin that takes Parla down while it loads is turned
//! off at the next launch, instead of taking every launch down with it.
//!
//! - Before the manager instantiates and activates a plugin (every path:
//!   GIF providers, link previews, panels, windows, message actions,
//!   pre-send checks) and around an install's commit,
//!   [`LoadingMarker::begin`] lists the plugin in `<data_dir>/plugins-loading`.
//!   The guard it returns takes the plugin off the list when the load returns,
//!   ok or error; the file goes with the last one. One small write each way,
//!   no polling and no timer.
//! - A guard dropped by a panic leaves its line: the panic may be about to end
//!   the process. A clean quit removes the file ([`LoadingMarker::clear`]).
//! - At launch, [`recover`] reads the file before the settings are loaded and
//!   before anything can load a plugin: each listed plugin is turned off in
//!   `settings.json` (the state its switch writes) and the file is removed.
//!   [`show_notice`] then logs one warning per plugin and queues the main
//!   window's notice ([`render`]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use components::controls::{ButtonKind, button, on_activate_app};
use components::icon::{Icon, IconName};
use gpui::{AnyElement, App, IntoElement, SharedString, Window, div, prelude::*};
use plugin_host::install::{SettingsFile, SettingsWriter as _};
use plugin_host::manifest::PluginId;
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// The marker's file name in the data folder.
pub const MARKER_FILE: &str = "plugins-loading";
/// Plugins one marker names at most (loads in flight at once are few).
const MAX_LISTED: usize = 16;
/// Characters of a plugin's name the marker keeps.
const MAX_NAME_CHARS: usize = 64;

/// `<data_dir>/plugins-loading`.
pub fn marker_path(data_dir: &Path) -> PathBuf {
    data_dir.join(MARKER_FILE)
}

/// A plugin the marker names: its id and the name its notice shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnedOff {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
struct Loading {
    next: u64,
    /// The loads in flight, oldest first, each with its guard's token.
    entries: Vec<(u64, TurnedOff)>,
}

/// The marker file and the loads in flight it lists.
pub struct LoadingMarker {
    path: PathBuf,
    loading: Mutex<Loading>,
}

impl LoadingMarker {
    pub fn new(path: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            path: path.into(),
            loading: Mutex::new(Loading::default()),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Lists plugin `id` (shown as `name`) until the returned guard drops.
    pub fn begin(self: &Arc<Self>, id: &str, name: &str) -> LoadGuard {
        let mut loading = self.lock();
        let token = loading.next;
        loading.next += 1;
        loading.entries.push((
            token,
            TurnedOff {
                id: id.to_owned(),
                name: clean_name(name, id),
            },
        ));
        self.write(&loading);
        LoadGuard {
            marker: self.clone(),
            token,
        }
    }

    /// Removes the file and forgets every load (a clean quit).
    pub fn clear(&self) {
        let mut loading = self.lock();
        loading.entries.clear();
        self.write(&loading);
    }

    fn end(&self, token: u64) {
        let mut loading = self.lock();
        loading.entries.retain(|(t, _)| *t != token);
        self.write(&loading);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Loading> {
        self.loading.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the list, or removes the file when nothing is loading.
    fn write(&self, loading: &Loading) {
        let result = if loading.entries.is_empty() {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        } else {
            let mut text = String::new();
            let mut seen: Vec<&str> = Vec::new();
            for (_, p) in &loading.entries {
                if seen.contains(&p.id.as_str()) || seen.len() >= MAX_LISTED {
                    continue;
                }
                seen.push(&p.id);
                text.push_str(&p.id);
                text.push('\t');
                text.push_str(&p.name);
                text.push('\n');
            }
            std::fs::write(&self.path, text)
        };
        if let Err(e) = result {
            crate::log::warn(&format!("plugin load marker: {}", e.kind()));
        }
    }
}

/// One load in flight; dropping it takes the plugin off the marker.
#[must_use = "the plugin leaves the marker when this drops"]
pub struct LoadGuard {
    marker: Arc<LoadingMarker>,
    token: u64,
}

impl Drop for LoadGuard {
    fn drop(&mut self) {
        // A panic may be about to end the process: the line stays, so the
        // next launch turns the plugin off.
        if std::thread::panicking() {
            return;
        }
        self.marker.end(self.token);
    }
}

/// The name on one marker line: one line of text, at most
/// [`MAX_NAME_CHARS`] characters, the id when empty.
fn clean_name(name: &str, id: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_NAME_CHARS)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        id.to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// The plugins the marker at `path` names, in order, without repeats. A line
/// that does not start with a valid plugin id is skipped.
pub fn read(path: &Path) -> Vec<TurnedOff> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<TurnedOff> = Vec::new();
    for line in text.lines() {
        let (id, name) = line.split_once('\t').unwrap_or((line, ""));
        let Some(id) = PluginId::parse(id.trim()) else {
            continue;
        };
        if out.iter().any(|p| p.id == id.as_str()) || out.len() >= MAX_LISTED {
            continue;
        }
        out.push(TurnedOff {
            id: id.as_str().to_owned(),
            name: clean_name(name, id.as_str()),
        });
    }
    out
}

/// What [`recover`] did at launch.
#[derive(Debug, Default)]
pub struct Recovered {
    /// The plugins turned off, for the notice.
    pub plugins: Vec<TurnedOff>,
    /// The ones whose setting could not be written, with why.
    pub failed: Vec<(String, io::ErrorKind)>,
}

impl Recovered {
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }
}

/// At launch, before the settings are read and before any plugin can load:
/// when the previous run died while loading a plugin, turns that plugin off
/// in `settings_file` and removes the marker. Nothing to do without one.
pub fn recover(data_dir: &Path, settings_file: &Path) -> Recovered {
    let path = marker_path(data_dir);
    if !path.exists() {
        return Recovered::default();
    }
    let plugins = read(&path);
    let settings = SettingsFile(settings_file.to_path_buf());
    let mut failed = Vec::new();
    for p in &plugins {
        if let Err(e) = settings.set_enabled(&p.id, false) {
            failed.push((p.id.clone(), e.kind()));
        }
    }
    let _ = std::fs::remove_file(&path);
    Recovered { plugins, failed }
}

/// Logs what [`recover`] did, one warning per plugin, and queues the main
/// window's notice. Call once the log is open and the banner exists.
pub fn show_notice(recovered: Recovered, cx: &mut App) {
    for p in &recovered.plugins {
        crate::log::warn(&format!(
            "plugin {} turned off: the previous run closed while loading it",
            p.id
        ));
    }
    for (id, kind) in &recovered.failed {
        crate::log::warn(&format!("plugin {id}: cannot save the setting: {kind}"));
    }
    if recovered.plugins.is_empty() {
        return;
    }
    let banner = cx.global_mut::<crate::toast::ConfigBanner>();
    banner.plugins_off.extend(recovered.plugins);
    banner.plugins_off.truncate(MAX_LISTED);
}

/// **Turn it back on**: writes `plugins.<id>.enabled = true` (the settings
/// watcher applies it) and closes the notice.
pub fn turn_back_on(id: &str, cx: &mut App) {
    let file = crate::app_state::config_paths(cx).map(|p| p.settings);
    if let Some(file) = file
        && let Err(e) = SettingsFile(file).set_enabled(id, true)
    {
        crate::log::warn(&format!(
            "plugin {id}: cannot save the setting: {}",
            e.kind()
        ));
    }
    dismiss(id, cx);
}

/// Closes the notice of plugin `id`.
pub fn dismiss(id: &str, cx: &mut App) {
    cx.global_mut::<crate::toast::ConfigBanner>()
        .plugins_off
        .retain(|p| p.id != id);
}

/// One of the notice's buttons.
pub type NoticeAction = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// What the notice's buttons do. Escape closes it like Open plugin settings
/// without opening anything.
pub struct NoticeActions {
    pub turn_on: NoticeAction,
    pub open_settings: NoticeAction,
    pub close: NoticeAction,
}

/// The notice over a scrim on the whole window, in the crash dialog's style:
/// an alert tile, the title and the sentence that names the plugin, then
/// Turn it back on and Open plugin settings.
pub fn render(name: &str, actions: NoticeActions, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let l = i18n::gpui::localizer(cx);
    let NoticeActions {
        turn_on,
        open_settings,
        close,
    } = actions;
    let title = t!(l, "plugin-safe-mode-title").into_owned();
    let detail = t!(l, "plugin-safe-mode-detail", plugin = name).into_owned();
    let card = div()
        .id("plugin-off-dialog")
        .debug_selector(|| "plugin-off-dialog".into())
        .role(gpui::Role::AlertDialog)
        .aria_label(title.clone())
        .occlude()
        .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                close(window, cx);
            }
        })
        .w_full()
        .max_w(metrics::LAYOUT_DIALOG_MD)
        .flex()
        .flex_col()
        .gap(metrics::SPACE_6)
        .p(metrics::SPACE_7)
        .rounded(metrics::RADIUS_TILE)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_SUGGESTION_TILE)
                        .rounded(metrics::RADIUS_MD)
                        .bg(tokens.warning_soft)
                        .child(
                            Icon::new(IconName::Plug)
                                .size(metrics::ICON_SIZE_MD)
                                .color(theme.status().warning),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::FONT_SIZE_XL)
                                .font_weight(metrics::FONT_WEIGHT_BOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .debug_selector(|| "plugin-off-detail".into())
                                .text_size(metrics::FONT_SIZE_SM)
                                .text_color(colors.text_muted)
                                .child(SharedString::from(detail)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .child(on_activate_app(
                    button(
                        "plugin-off-turn-on",
                        t!(l, "plugin-safe-mode-turn-on").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "plugin-off-turn-on".into()),
                    turn_on,
                ))
                .child(div().flex_1())
                .child(on_activate_app(
                    button(
                        "plugin-off-settings",
                        t!(l, "plugin-safe-mode-settings").into_owned(),
                        ButtonKind::Primary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "plugin-off-settings".into()),
                    open_settings,
                )),
        );
    crate::crash_dialog::over_scrim("plugin-off-scrim", card.into_any_element(), window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(dir: &Path) -> Arc<LoadingMarker> {
        LoadingMarker::new(marker_path(dir))
    }

    fn ids(path: &Path) -> Vec<String> {
        read(path).into_iter().map(|p| p.id).collect()
    }

    /// The file names the plugin while its load runs and is gone once the
    /// load returns.
    #[test]
    fn a_load_is_listed_until_it_returns() {
        let dir = tempfile::tempdir().unwrap();
        let m = marker(dir.path());
        assert!(!m.path().exists(), "nothing loads yet");
        let guard = m.begin("standup-notes", "Standup notes");
        assert_eq!(
            read(m.path()),
            [TurnedOff {
                id: "standup-notes".into(),
                name: "Standup notes".into()
            }]
        );
        drop(guard);
        assert!(!m.path().exists(), "the load returned");
    }

    /// Two loads at once: both are listed, and the file stays while either
    /// runs.
    #[test]
    fn concurrent_loads_are_listed_together() {
        let dir = tempfile::tempdir().unwrap();
        let m = marker(dir.path());
        let a = m.begin("standup-notes", "Standup notes");
        let b = m.begin("github-previewer", "GitHub previewer");
        assert_eq!(ids(m.path()), ["standup-notes", "github-previewer"]);
        drop(a);
        assert_eq!(ids(m.path()), ["github-previewer"]);
        // The same plugin twice (an install and a load) is one line.
        let c = m.begin("github-previewer", "GitHub previewer");
        assert_eq!(ids(m.path()), ["github-previewer"]);
        drop(b);
        assert_eq!(ids(m.path()), ["github-previewer"]);
        drop(c);
        assert!(!m.path().exists());
    }

    /// A process that dies mid-load runs no destructor: the line stays. A
    /// guard dropped by a panic leaves it too.
    #[test]
    fn a_load_that_never_returns_or_panics_stays_listed() {
        let dir = tempfile::tempdir().unwrap();
        let m = marker(dir.path());
        std::mem::forget(m.begin("standup-notes", "Standup notes"));
        assert_eq!(ids(m.path()), ["standup-notes"]);

        let m2 = marker(&dir.path().join("other"));
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        let m3 = m2.clone();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _guard = m3.begin("github-previewer", "GitHub previewer");
            panic!("the plugin load panicked");
        }));
        assert_eq!(ids(m2.path()), ["github-previewer"]);
        // A clean quit forgets it.
        m2.clear();
        assert!(!m2.path().exists());
    }

    /// Names are one line and bounded; a line without a valid id is skipped.
    #[test]
    fn marker_lines_are_sanitised() {
        let dir = tempfile::tempdir().unwrap();
        let m = marker(dir.path());
        let long = "x".repeat(200);
        let _a = m.begin("standup-notes", "Stand\nup\tnotes");
        let _b = m.begin("github-previewer", &long);
        let _c = m.begin("kv-demo", "  ");
        let lines = read(m.path());
        assert_eq!(lines[0].name, "Stand up notes");
        assert_eq!(lines[1].name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(lines[2].name, "kv-demo", "an empty name shows the id");
        std::fs::write(m.path(), "../evil\tEvil\n\nstandup-notes\n").unwrap();
        assert_eq!(
            read(m.path()),
            [TurnedOff {
                id: "standup-notes".into(),
                name: "standup-notes".into()
            }]
        );
    }

    /// Marker present at launch: each plugin it names is turned off in
    /// `settings.json` and the marker is removed.
    #[test]
    fn recover_turns_the_plugin_off_and_removes_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        std::fs::write(
            &settings,
            "{\n  // mine\n  \"plugins\": { \"standup-notes\": { \"enabled\": true } }\n}\n",
        )
        .unwrap();
        std::mem::forget(marker(dir.path()).begin("standup-notes", "Standup notes"));
        let out = recover(dir.path(), &settings);
        assert_eq!(
            out.plugins,
            [TurnedOff {
                id: "standup-notes".into(),
                name: "Standup notes".into()
            }]
        );
        assert!(out.failed.is_empty());
        assert!(!marker_path(dir.path()).exists(), "the marker is removed");
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("// mine"), "comments stay: {text}");
        let value: serde_json::Value = serde_json::from_str(&text.replace("// mine", "")).unwrap();
        assert_eq!(value["plugins"]["standup-notes"]["enabled"], false);
        // Nothing to do on the launch after.
        assert!(recover(dir.path(), &settings).is_empty());
    }

    /// No marker: nothing is read or written.
    #[test]
    fn recover_without_a_marker_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        assert!(recover(dir.path(), &settings).is_empty());
        assert!(!settings.exists(), "settings.json is not created");
    }
}
