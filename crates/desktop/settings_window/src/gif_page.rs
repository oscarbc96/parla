//! The Plugins page of the Settings window: the official GIF search providers
//! (GIPHY, KLIPY) with their switch, their API key and the hosts they talk to,
//! plus the rating limit and how a picked GIF is sent. The same page also
//! lists renderer plugins such as the GitHub plugin, with their own
//! install controls and local executable paths.
//!
//! A provider runs only when it is on and has an `api_key`: the key lives in
//! the system keychain (the development credentials file in a debug build),
//! never in `settings.json` and never on screen. `plugins.<id>.enabled`,
//! `plugins.<id>.exec.<program>`, `gifs.rating` and `gifs.send_as` are
//! ordinary settings keys, written through [`SettingChange`] like the other
//! pages'.

use components::a11y::Named as _;
use std::collections::BTreeMap;
use std::path::PathBuf;

use client_plugin_host::manifest::{ArgPattern, Manifest, SettingKind, SettingSpec, SettingValue};
use components::controls::{ButtonKind, button, button_frame, compact};
use components::settings_controls::{
    segment, segmented, settings_row, stepper, stepper_button, switch, tag,
};
use components::text_input::{TextInput, TextInputEvent};
use gpui::{AnyElement, Context, Entity, Focusable as _, Subscription, Window, div, prelude::*};
use settings::{GifSendAs, Settings};
use themes::{ActiveTheme as _, metrics};

use super::{SettingChange, SettingsView, json_text};
use crate::plugins::browser::Listing;
use crate::plugins::exec::{ExecPathProblem, ExecResolver, UserPath};
use crate::plugins::manager::FileInstallError;
use crate::plugins::{
    InstallFailure, PluginBlock, PluginManager, PluginStop, ProviderInfo, ProviderState, official,
};
use client_plugin_host::lifecycle::FailureReason;
use components::gif_picker::folder::MY_GIFS;

const GH_PLUGIN: &str = "github";
const GH_PROGRAM: &str = "gh";

/// A string from the GitHub plugin's own catalog.
fn gh_text(l: &i18n::Localizer, key: &str) -> String {
    client_plugin_host::i18n::text(l, GH_PLUGIN, key)
}

/// Which card an install was started from (where its error shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallCard {
    Gif,
    Github,
    /// A card of the plugin browser.
    Browser,
    /// "Install from file…" in the page header (an unverified package).
    File,
}

/// What an install in flight is working on (the card's Install or Update
/// button shows a spinner and every install button waits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstallBusy {
    /// Fetching, staging or committing official plugin `id`.
    Plugin(String),
    /// Staging or committing a package picked from a file.
    File,
}

/// How an install control stands while an install may be in flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InstallState {
    /// Nothing is installing: the control works.
    Idle,
    /// This control's own install is in flight: it spins.
    Busy,
    /// Another install is in flight: the control waits.
    Blocked,
}

/// An Install or Update button: `key` is its element id and debug selector,
/// which becomes `<key>-busy` while its install runs and `<key>-disabled`
/// while another one does (`idle_suffix` otherwise). Busy keeps the label
/// and its accessible name and adds the spinner before it; busy and blocked
/// buttons are disabled (no click, no tab stop). The caller wires the click
/// only when the state is [`InstallState::Idle`].
#[allow(clippy::too_many_arguments)]
pub(super) fn install_button(
    key: String,
    label: String,
    kind: ButtonKind,
    enabled: bool,
    state: InstallState,
    idle_suffix: &str,
    l: &i18n::Localizer,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    let selector = match state {
        InstallState::Idle => format!("{key}{idle_suffix}"),
        InstallState::Busy => format!("{key}-busy"),
        InstallState::Blocked => format!("{key}-disabled"),
    };
    let ink = match kind {
        ButtonKind::Primary => colors.text_on_accent,
        ButtonKind::Secondary => colors.text,
    };
    let spinner = (state == InstallState::Busy).then(|| {
        components::Spinner::new(
            format!("{key}-spinner"),
            t!(l, "plugin-install-working").into_owned(),
            metrics::ICON_SIZE_SM,
        )
        .color(ink)
    });
    compact(button_frame(
        key,
        kind,
        enabled && state == InstallState::Idle,
        colors,
    ))
    .aria_label(label.clone())
    .debug_selector(move || selector.clone())
    .gap(metrics::SPACE_3)
    .children(spinner)
    .child(label)
}

/// An Install from file button: `small_button_with_icon`, with the spinner in
/// the icon's place while the file installs, disabled while any install runs.
pub(super) fn file_install_button(
    key: &'static str,
    icon: components::icon::IconName,
    kind: ButtonKind,
    state: InstallState,
    l: &i18n::Localizer,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    let label = t!(l, "settings-plugins-install-file").into_owned();
    let ink = match kind {
        ButtonKind::Primary => colors.text_on_accent,
        ButtonKind::Secondary => colors.text,
    };
    let glyph: gpui::AnyElement = if state == InstallState::Busy {
        components::Spinner::new(
            format!("{key}-spinner"),
            t!(l, "plugin-install-working").into_owned(),
            metrics::ICON_SIZE_SM,
        )
        .color(ink)
        .into_any_element()
    } else {
        components::icon::Icon::new(icon)
            .size(metrics::ICON_SIZE_SM)
            .color(ink)
            .into_any_element()
    };
    button_frame(key, kind, state == InstallState::Idle, colors)
        .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py_0()
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
        .gap(metrics::SPACE_4)
        .aria_label(label.clone())
        .child(glyph)
        .child(label)
        .flex_none()
        .debug_selector(move || key.into())
}

/// The open install consent dialog and the plugin it answers for.
pub(crate) struct InstallPane {
    id: String,
    card: InstallCard,
    dialog: Entity<components::plugin_install::PluginInstallDialog>,
    _sub: Subscription,
}

/// The dimmed overlay with the install dialog centred on it. Clicks behind it
/// do nothing; Escape or Cancel close it.
pub(crate) fn render_install(
    pane: &InstallPane,
    cx: &mut Context<SettingsView>,
) -> impl IntoElement {
    let overlay = themes::parla_tokens(cx.theme()).bg_overlay;
    div()
        .id("plugin-install-scrim")
        .debug_selector(|| "plugin-install-scrim".into())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_center()
        .p(metrics::SPACE_10)
        .bg(overlay)
        .occlude()
        .child(pane.dialog.clone())
}

/// Why a package chosen from a file was refused, in the active language.
fn file_error_text(l: &i18n::Localizer, e: FileInstallError) -> String {
    match e {
        FileInstallError::NotAPackage => t!(l, "settings-plugins-file-not-package"),
        FileInstallError::TooLarge => t!(l, "settings-plugins-file-too-large"),
        FileInstallError::Invalid => t!(l, "settings-plugins-file-invalid"),
        FileInstallError::OfficialId => t!(l, "settings-plugins-file-official"),
        FileInstallError::AlreadyInstalled => t!(l, "settings-plugins-file-installed"),
        FileInstallError::RunsPrograms => t!(l, "settings-plugins-file-runs-programs"),
        FileInstallError::NeedsNewerApp => t!(l, "settings-plugins-file-newer-app"),
        FileInstallError::Failed => t!(l, "settings-plugins-file-failed"),
    }
    .into_owned()
}

/// Why a saved or typed program path cannot be used, in the active language.
pub fn path_problem_text(l: &i18n::Localizer, problem: ExecPathProblem) -> String {
    match problem {
        ExecPathProblem::NotAbsolute => gh_text(l, "exec-not-absolute"),
        ExecPathProblem::NotFound => gh_text(l, "exec-not-found"),
        ExecPathProblem::Directory => gh_text(l, "exec-directory"),
        ExecPathProblem::NotExecutable => gh_text(l, "exec-not-executable"),
    }
}

/// Why installing an official plugin from `card` failed, in the active
/// language; `None` for a failure the card's generic message covers.
pub fn install_failure_text(
    l: &i18n::Localizer,
    card: InstallCard,
    failure: &InstallFailure,
) -> Option<String> {
    let text = match failure {
        // The Plugins page card has the path field right below.
        InstallFailure::ProgramMissing(program) if card == InstallCard::Github => t!(
            l,
            "settings-plugin-install-program-missing",
            program = program.as_str()
        ),
        InstallFailure::ProgramMissing(program) => {
            t!(
                l,
                "plugin-browser-program-missing",
                program = program.as_str()
            )
        }
        InstallFailure::NotInBuild => t!(l, "plugin-install-error-not-in-build"),
        InstallFailure::IndexUnavailable => t!(l, "plugin-install-error-index-unavailable"),
        InstallFailure::IndexExpired => t!(l, "plugin-install-error-index-expired"),
        InstallFailure::Offline => t!(l, "plugin-install-error-offline"),
        InstallFailure::NotPublished => t!(l, "plugin-install-error-not-published"),
        InstallFailure::Download => t!(l, "plugin-install-error-download"),
        InstallFailure::Verification => t!(l, "plugin-install-error-verification"),
        InstallFailure::NeedsNewerApp => t!(l, "plugin-install-error-newer-app"),
        InstallFailure::GrantChanged => t!(l, "plugin-install-error-grant-changed"),
        InstallFailure::Blocked => t!(l, "plugin-install-error-blocked"),
        InstallFailure::VersionUnavailable => t!(l, "plugin-install-error-version-unavailable"),
        InstallFailure::AlreadyInstalled => t!(l, "plugin-install-error-already-installed"),
        InstallFailure::NotPending | InstallFailure::Failed => return None,
    };
    Some(text.into_owned())
}

/// The `gh` facts the Plugins card shows. In the app these come from the exec
/// resolver and the plugin manager; a scenario or test sets this global to pin
/// them instead, so nothing on screen depends on the machine's `PATH`, a real
/// executable file or a temporary settings file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubExecState {
    /// The path printed after "gh found at"; `None` is the missing state.
    pub detected: Option<PathBuf>,
    /// The `exec.gh` value shown in the field; empty means "use the login PATH".
    pub user_path: String,
    /// Why `user_path` cannot be used; `None` when it is empty or usable.
    pub path_problem: Option<ExecPathProblem>,
    /// Whether to show Uninstall and the plugin's own settings.
    pub installed: bool,
    /// The on/off state of the plugin's switch.
    pub enabled: bool,
}

impl gpui::Global for GithubExecState {}

/// Set by the visual tests: every official plugin counts as packaged in this
/// build, at its manifest's version, so the plugin browser's golden does not
/// depend on whether `client-plugins:package` ran before the build (CI's UI job does
/// not run it).
#[derive(Clone, Copy, Debug, Default)]
pub struct PinnedCatalogPackaged;

impl gpui::Global for PinnedCatalogPackaged {}

/// The versions a scenario pins for every official plugin's Version menu,
/// newest first, in place of the signed index's (which a scenario has not).
#[derive(Clone, Debug, Default)]
pub struct PinnedPluginVersions(pub Vec<semver::Version>);

impl gpui::Global for PinnedPluginVersions {}

/// The version a scenario pins as every official plugin's packaged one, in
/// place of the manifest's, so a plugin release changes no golden.
#[derive(Clone, Debug)]
pub struct PinnedPackagedVersion(pub semver::Version);

impl gpui::Global for PinnedPackagedVersion {}

/// Plugin stops a scenario pins, ahead of the manager's record: the stopped
/// card then shows without running a plugin until it fails.
#[derive(Clone, Debug, Default)]
pub struct PinnedPluginStops(pub Vec<(String, PluginStop)>);

impl gpui::Global for PinnedPluginStops {}

/// The last stop of plugin `id`: a pinned one, else the manager's.
fn plugin_stop(id: &str, cx: &gpui::App) -> Option<PluginStop> {
    if let Some(pinned) = cx.try_global::<PinnedPluginStops>() {
        return pinned.0.iter().find(|(p, _)| p == id).map(|(_, s)| *s);
    }
    cx.try_global::<PluginManager>()?.last_stop(id)
}

/// Clears plugin `id`'s stop, pinned or recorded.
fn forget_stop(id: &str, cx: &mut gpui::App) {
    if let Some(manager) = cx.try_global::<PluginManager>().cloned() {
        manager.forget_stop(id);
    }
    if cx.has_global::<PinnedPluginStops>() {
        cx.global_mut::<PinnedPluginStops>()
            .0
            .retain(|(p, _)| p != id);
    }
}

/// Plugin blocks a scenario pins, ahead of the manager's record: the blocked
/// card then shows without an index that blocks anything.
#[derive(Clone, Debug, Default)]
pub struct PinnedPluginBlocks(pub Vec<(String, PluginBlock)>);

impl gpui::Global for PinnedPluginBlocks {}

/// Why the signed index turned plugin `id` off: a pinned block, else the
/// manager's.
fn plugin_block(id: &str, cx: &gpui::App) -> Option<PluginBlock> {
    if let Some(pinned) = cx.try_global::<PinnedPluginBlocks>() {
        return pinned
            .0
            .iter()
            .find(|(p, _)| p == id)
            .map(|(_, b)| b.clone());
    }
    cx.try_global::<PluginManager>()?.block_of(id)
}

/// The stopped card's reason line, in the active language.
fn stop_reason(stop: &PluginStop, l: &i18n::Localizer) -> String {
    match stop.reason {
        FailureReason::MemoryLimit => {
            t!(l, "plugin-stopped-memory", mb = stop.memory_mb).into_owned()
        }
        FailureReason::Deadline => t!(l, "plugin-stopped-deadline").into_owned(),
        FailureReason::Crashed => t!(l, "plugin-stopped-crashed").into_owned(),
    }
}

/// One edit the page's settings controls make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GifChange {
    /// `plugins.<id>.enabled`.
    Enabled(String, bool),
    /// `gifs.rating`, one of `g`, `pg`, `pg-13` or `r`.
    Rating(&'static str),
    /// `gifs.send_as`.
    SendAs(GifSendAs),
    /// `gifs.folder`: the My GIFs folder, `None` for none.
    Folder(Option<String>),
    /// `gifs.providers`: the picker's tabs, in order.
    Providers(Vec<String>),
    /// `plugins.auto_update`: apply official updates that ask for no new
    /// permissions when Parla starts.
    AutoUpdate(bool),
}

impl GifChange {
    pub fn key_path(&self) -> Vec<String> {
        match self {
            Self::Enabled(id, _) => vec!["plugins".into(), id.clone(), "enabled".into()],
            Self::Rating(_) => vec!["gifs".into(), "rating".into()],
            Self::SendAs(_) => vec!["gifs".into(), "send_as".into()],
            Self::Folder(_) => vec!["gifs".into(), "folder".into()],
            Self::Providers(_) => vec!["gifs".into(), "providers".into()],
            Self::AutoUpdate(_) => vec!["plugins".into(), "auto_update".into()],
        }
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::Enabled(_, on) => json_text(on),
            Self::Rating(value) => json_text(value),
            Self::SendAs(value) => json_text(value),
            Self::Folder(value) => json_text(value),
            Self::Providers(value) => json_text(value),
            Self::AutoUpdate(on) => json_text(on),
        }
    }
}

impl SettingChange for GifChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        GifChange::raw_json(self)
    }
}

/// An edit to a plugin's own settings, rather than to the GIF providers' keys
/// or the sending options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginChange {
    /// `plugins.<id>.exec.<program>`. An empty `value` clears the override.
    Exec {
        plugin: String,
        program: String,
        value: String,
    },
    /// `plugins.<id>.config.<key>`: one of the plugin's declared `[[settings]]`.
    Config {
        plugin: String,
        key: String,
        value: serde_json::Value,
    },
}

impl PluginChange {
    /// Writes `plugins.<id>.exec.<program>`: the GitHub card uses
    /// `github` and `gh`.
    pub fn exec(
        plugin: impl Into<String>,
        program: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::Exec {
            plugin: plugin.into(),
            program: program.into(),
            value: value.into(),
        }
    }

    /// Writes a boolean plugin setting.
    pub fn config_bool(plugin: &str, key: &str, on: bool) -> Self {
        Self::Config {
            plugin: plugin.to_owned(),
            key: key.to_owned(),
            value: serde_json::Value::Bool(on),
        }
    }

    /// Writes an integer plugin setting, but only inside the manifest's range.
    /// An out-of-range value is rejected before anything reaches the file.
    pub fn config_int(plugin: &str, key: &str, value: i64, min: i64, max: i64) -> Option<Self> {
        (value >= min && value <= max).then(|| Self::Config {
            plugin: plugin.to_owned(),
            key: key.to_owned(),
            value: serde_json::Value::Number(value.into()),
        })
    }

    pub fn key_path(&self) -> Vec<String> {
        match self {
            Self::Exec {
                plugin, program, ..
            } => vec![
                "plugins".into(),
                plugin.clone(),
                "exec".into(),
                program.clone(),
            ],
            Self::Config { plugin, key, .. } => vec![
                "plugins".into(),
                plugin.clone(),
                "config".into(),
                key.clone(),
            ],
        }
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::Exec { value, .. } => json_text(value),
            Self::Config { value, .. } => value.to_string(),
        }
    }
}

impl SettingChange for PluginChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        PluginChange::raw_json(self)
    }
}

/// `list` with `id` moved `delta` places (-1 up, 1 down). Unchanged at the
/// ends or when `id` is not in it.
pub fn move_provider(list: &[String], id: &str, delta: isize) -> Vec<String> {
    let mut out = list.to_vec();
    let Some(from) = out.iter().position(|p| p == id) else {
        return out;
    };
    let to = from as isize + delta;
    if to < 0 || to as usize >= out.len() {
        return out;
    }
    out.swap(from, to as usize);
    out
}

/// The tab title of `gifs.providers` entry `id`, or `None` for an id the
/// picker does not know (it shows no tab for it).
fn provider_title(id: &str, l: &i18n::Localizer) -> Option<String> {
    if id == MY_GIFS {
        return Some(l.format("components", "gif-my-gifs", None).into_owned());
    }
    official::get(id)
        .filter(|o| o.kind == official::OfficialKind::Media)
        .map(|o| o.title.to_owned())
}

/// The key fields of the page, made on first use, and the last key failure.
pub(super) struct GifUi {
    inputs: BTreeMap<String, Entity<TextInput>>,
    /// Why the last Save or Remove failed, in the active language.
    error: Option<String>,
    /// The GitHub plugin's `gh` path field, made once.
    gh: Option<Entity<TextInput>>,
    /// Why the last renderer Install or Uninstall failed, in the active language.
    plugin_error: Option<String>,
    /// Why the last gh path was rejected, shown under the field.
    path_error: Option<String>,
    /// Why the last "Install from file…" or local Uninstall failed, in the
    /// active language.
    file_error: Option<String>,
    /// The field holds an uncommitted edit. Clicking Save blurs the field;
    /// without this the render would replace the draft with the saved setting
    /// before `save_gh_path` could read it.
    gh_dirty: bool,
    /// Keeps the draft watcher alive for as long as the field does.
    _gh_sub: Option<Subscription>,
}

impl GifUi {
    pub(super) fn new() -> Self {
        Self {
            inputs: BTreeMap::new(),
            error: None,
            gh: None,
            plugin_error: None,
            path_error: None,
            file_error: None,
            gh_dirty: false,
            _gh_sub: None,
        }
    }
}

/// A provider row: what the page shows and what the controls write.
struct Row {
    id: String,
    title: String,
    hosts: Vec<String>,
    key_url: Option<String>,
    enabled: bool,
    /// `Some(false)` when the provider has no key; `None` while unknown.
    key_saved: Option<bool>,
    installed: bool,
    unavailable: bool,
}

fn rows(s: &Settings, cx: &gpui::App) -> Vec<Row> {
    let manager = cx.try_global::<PluginManager>();
    match manager {
        Some(m) => m
            .providers_cached(&s.gifs, &s.plugins)
            .into_iter()
            .map(|p| row_from_info(p, s, m))
            .collect(),
        None => s
            .gifs
            .providers
            .iter()
            .filter_map(|id| crate::plugins::official::get(id))
            .map(|o| Row {
                id: o.id.to_owned(),
                title: o.title.to_owned(),
                hosts: o.hosts.iter().map(|h| (*h).to_owned()).collect(),
                key_url: o.key_url.map(str::to_owned),
                enabled: s.plugins.entry(o.id).is_some_and(|e| e.enabled),
                key_saved: None,
                installed: false,
                // No manager, no plugin index.
                unavailable: !cx.has_global::<PinnedCatalogPackaged>(),
            })
            .collect(),
    }
}

fn row_from_info(p: ProviderInfo, s: &Settings, m: &PluginManager) -> Row {
    Row {
        // The switch shows the settings key, not whether the key happens to
        // be present: an enabled provider without a key still says on.
        enabled: s.plugins.entry(&p.id).is_some_and(|e| e.enabled),
        key_saved: m.key_known(&p.id),
        installed: p.state.installed(),
        unavailable: p.state == ProviderState::Unavailable,
        id: p.id,
        title: p.title,
        hosts: p.hosts,
        key_url: p.key_url,
    }
}

/// The GitHub plugin's state. The manager's cached provider list is the
/// source of truth for what is installed; it only lists `gifs.providers`, so
/// ask it about this one plugin without changing that list. Without a manager
/// (a bare settings window) the plugin's settings entry is the best guess.
fn github_state(s: &Settings, cx: &gpui::App) -> (bool, bool) {
    let manager_state = cx.try_global::<PluginManager>().map(|m| {
        let mut probe = s.gifs.clone();
        probe.providers = vec![GH_PLUGIN.into()];
        m.providers_cached(&probe, &s.plugins)
            .into_iter()
            .next()
            .map(|p| p.state)
    });
    let state = manager_state.flatten().unwrap_or_else(|| {
        if crate::plugins::official::get(GH_PLUGIN)
            .is_none_or(|_| !cx.has_global::<PinnedCatalogPackaged>())
        {
            ProviderState::Unavailable
        } else if s.plugins.entry(GH_PLUGIN).is_some() {
            ProviderState::NeedsSetup
        } else {
            ProviderState::NotInstalled
        }
    });
    (state.installed(), state == ProviderState::Unavailable)
}

/// A boolean setting's live value, or the manifest's default.
fn config_bool(s: &Settings, key: &str, default: bool) -> bool {
    s.plugins
        .entry(GH_PLUGIN)
        .and_then(|e| e.config.get(key))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(default)
}

/// An integer setting's live value. A hand-edited out-of-range value is
/// clamped for display; only in-range values are written by the controls.
fn config_int(s: &Settings, key: &str, default: i64, min: i64, max: i64) -> i64 {
    s.plugins
        .entry(GH_PLUGIN)
        .and_then(|e| e.config.get(key))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(default)
        .clamp(min, max)
}

fn manifest_default_bool(spec: &SettingSpec) -> bool {
    matches!(spec.default, Some(SettingValue::Boolean(true)))
}

fn manifest_default_int(spec: &SettingSpec) -> i64 {
    match spec.default {
        Some(SettingValue::Integer(n)) => n,
        _ => 0,
    }
}

fn manifest_bounds(spec: &SettingSpec) -> Option<(i64, i64)> {
    match spec.kind {
        SettingKind::Integer { min, max } => {
            Some((min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX)))
        }
        _ => None,
    }
}

/// The read shapes (`allow`) of a manifest, in manifest order, as command
/// lines. The permission card and its test read the same lines from the
/// same source.
pub fn github_exec_lines(manifest: &Manifest) -> Vec<String> {
    manifest
        .capabilities
        .exec
        .iter()
        .flat_map(|rule| {
            let program = rule.program.clone();
            rule.allow.iter().map(move |shape| {
                let args = shape
                    .0
                    .iter()
                    .map(|part| part.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{program} {args}")
            })
        })
        .collect()
}

/// The write shapes (`write`) of a manifest, in manifest order, as command
/// lines: what the plugin can post as the user. `text` stands for the free
/// text of a `--flag=**` element (`--body=<your text>`), because `**` says
/// nothing to someone reading the card.
pub fn github_exec_write_lines(manifest: &Manifest, text: &str) -> Vec<String> {
    manifest
        .capabilities
        .exec
        .iter()
        .flat_map(|rule| {
            let program = rule.program.clone();
            rule.write.iter().map(move |shape| {
                let args = shape
                    .0
                    .iter()
                    .map(|part| match part {
                        ArgPattern::Text(prefix) => format!("{prefix}<{text}>"),
                        other => other.as_str().into_owned(),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{program} {args}")
            })
        })
        .collect()
}

/// The renderer URL patterns of a manifest. The ten blob depths and the two
/// gist shapes collapse to one line each, so a permission card fits on screen.
pub fn github_pattern_lines(manifest: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    for renderer in &manifest.contributions.renderers {
        for pattern in &renderer.patterns {
            let line = if pattern.starts_with("github.com/*/*/blob/") {
                "github.com/*/*/blob/*"
            } else if pattern.starts_with("gist.github.com/") {
                "gist.github.com/*"
            } else {
                pattern.as_str()
            };
            if !out.iter().any(|seen| seen == line) {
                out.push(line.to_owned());
            }
        }
    }
    out
}

impl SettingsView {
    pub(super) fn plugins_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let s = self.settings(cx);
        let rows = rows(&s, cx);
        // Versions, updates and capability chips, as the plugin browser
        // shows them.
        let listings = super::plugin_browser::listings(&self.path, l, cx);

        // Read every provider's key names once, so "Key saved" is true; the
        // answer comes back on the main thread through the secrets store.
        self.prime_gif_keys(cx);

        let mut providers = div().flex().flex_col().gap(metrics::SPACE_5);
        if rows.is_empty() {
            providers = providers.child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-gif-no-providers").into_owned()),
            );
        }
        for r in rows {
            let id = r.id.clone();
            let toggle_id = id.clone();
            let toggle = switch(
                format!("settings-gif-{id}-enabled"),
                r.enabled,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .when(self.a11y, |el| {
                el.a11y_switch(true, || r.title.clone(), r.enabled)
            });
            let enabled = if r.installed {
                self.wire(toggle, cx, move |v, _, cx| {
                    let now = v
                        .settings(cx)
                        .plugins
                        .entry(&toggle_id)
                        .is_some_and(|e| e.enabled);
                    v.apply(GifChange::Enabled(toggle_id.clone(), !now), cx)
                })
            } else {
                toggle
                    .tab_stop(false)
                    .opacity(colors.opacity.disabled.unwrap_or(0.5))
            };
            let key_control = if r.installed {
                let input = self.gif_input(&id, l, cx);
                let focused = input.focus_handle(cx).is_focused(window);
                let field_id = id.clone();
                let key_field = div()
                    .debug_selector(move || format!("settings-gif-{field_id}-key"))
                    .flex()
                    .items_center()
                    .min_h(metrics::SPACE_10)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_2)
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(if focused {
                        gpui::transparent_black()
                    } else {
                        tokens.border_control
                    })
                    .bg(colors.surface_background)
                    .text_size(metrics::font_size_md())
                    .when(focused, |d| d.shadow(components::controls::ring(&colors)))
                    .w(metrics::LAYOUT_FIELD_MD)
                    .child(input);
                let save_id = id.clone();
                let save = self.wire(
                    compact(button(
                        format!("settings-gif-{id}-save"),
                        t!(l, "settings-gif-save").into_owned(),
                        ButtonKind::Primary,
                        true,
                        &colors,
                    ))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("settings-gif-{id}-save")
                    }),
                    cx,
                    move |v, _, cx| v.save_gif_key(&save_id, cx),
                );
                let remove_id = id.clone();
                let has_key = r.key_saved != Some(false);
                let remove = self.wire(
                    compact(button(
                        format!("settings-gif-{id}-remove"),
                        t!(l, "settings-gif-remove").into_owned(),
                        ButtonKind::Secondary,
                        has_key,
                        &colors,
                    ))
                    .debug_selector({
                        let id = id.clone();
                        move || format!("settings-gif-{id}-remove")
                    }),
                    cx,
                    move |v, _, cx| v.remove_gif_key(&remove_id, cx),
                );
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(key_field)
                    .child(save)
                    .child(remove)
            } else {
                div()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("settings-gif-{id}-key-disabled")
                    })
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(
                        t!(l, "settings-gif-install-first", title = r.title.clone()).into_owned(),
                    )
            };
            let key_help = if !r.installed {
                None
            } else if r.key_saved == Some(true) {
                Some(t!(l, "settings-gif-key-saved").into_owned().into())
            } else {
                Some(t!(l, "settings-gif-key-help").into_owned().into())
            };
            let install_id = id.clone();
            let manage: gpui::AnyElement = if r.unavailable {
                tag(
                    t!(l, "settings-gif-unavailable").into_owned(),
                    tokens.warning_soft,
                    colors.text,
                )
                .into_any_element()
            } else if r.installed {
                let id = install_id.clone();
                let selector = id.clone();
                self.wire(
                    compact(button(
                        format!("settings-gif-{install_id}-uninstall"),
                        t!(l, "settings-gif-uninstall").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    ))
                    .debug_selector(move || format!("settings-gif-{selector}-uninstall")),
                    cx,
                    move |v, _, cx| v.uninstall_gif(&id, cx),
                )
                .into_any_element()
            } else {
                let id = install_id.clone();
                let selector = id.clone();
                let state = self.install_state(&id);
                let button = install_button(
                    format!("settings-gif-{selector}-install"),
                    t!(l, "settings-gif-install").into_owned(),
                    ButtonKind::Primary,
                    true,
                    state,
                    "",
                    l,
                    &colors,
                );
                if state == InstallState::Idle {
                    self.wire(button, cx, move |v, window, cx| {
                        v.install_gif(&id, window, cx)
                    })
                    .into_any_element()
                } else {
                    button.into_any_element()
                }
            };

            let block = plugin_block(&id, cx).filter(|_| r.installed);
            let blocked = block
                .as_ref()
                .map(|b| self.blocked_block(&id, &r.title, b, l, cx));
            let stopped = plugin_stop(&id, cx)
                .filter(|_| r.installed && block.is_none())
                .map(|stop| self.stopped_block(&id, &r.title, &stop, l, cx));
            let listing = listings
                .iter()
                .find(|x| x.id == id)
                .filter(|x| r.installed && x.installed.is_some());
            let (version, update) = self.plugin_version(&id, listing, InstallCard::Gif, l, cx);
            let versions = self.version_controls(listing, InstallCard::Gif, window, l, cx);
            let chips = listing.filter(|x| !x.chips.is_empty()).map(|x| {
                div().flex().flex_wrap().gap(metrics::SPACE_2).children(
                    x.chips.iter().enumerate().map(|(i, chip)| {
                        let selector = id.clone();
                        super::plugin_browser::capability_chip(chip, l, cx)
                            .debug_selector(move || format!("settings-gif-{selector}-chip-{i}"))
                    }),
                )
            });
            let mut card = div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .p(metrics::SPACE_5)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.surface_background)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_x(metrics::SPACE_3)
                                .gap_y(metrics::SPACE_1)
                                .child(
                                    div()
                                        .text_size(metrics::font_size_md())
                                        .font_weight(metrics::font_weight_semibold())
                                        .child(r.title.clone()),
                                )
                                .children(version)
                                .children(update),
                        )
                        .children((r.key_saved == Some(true)).then(|| {
                            tag(
                                t!(l, "settings-gif-key-saved").into_owned(),
                                tokens.success_soft,
                                colors.text,
                            )
                        }))
                        .child(manage),
                )
                .children(chips)
                .children(blocked)
                .children(stopped)
                .children(versions)
                // A blocked plugin has no switch: the index turned it off.
                .children(block.is_none().then(|| {
                    settings_row(
                        t!(l, "settings-gif-enabled").into_owned(),
                        None,
                        enabled,
                        &colors,
                        subtle,
                    )
                }))
                .child(settings_row(
                    t!(l, "settings-gif-key").into_owned(),
                    key_help,
                    key_control,
                    &colors,
                    subtle,
                ))
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(subtle)
                        .child(
                            t!(l, "settings-gif-hosts", hosts = r.hosts.join(", ")).into_owned(),
                        ),
                );
            if let Some(url) = r.key_url.clone().filter(|_| r.installed) {
                let link_id = format!("settings-gif-{id}-get-key");
                card = card.child(
                    div()
                        .id(link_id)
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .rounded(metrics::radius_sm())
                        .w(metrics::LAYOUT_FIELD_MD)
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_accent)
                        .hover(|s| s.underline())
                        .when(self.a11y, |el| {
                            el.role(gpui::Role::Link)
                                .aria_label(t!(l, "settings-gif-get-key").into_owned())
                        })
                        .child(t!(l, "settings-gif-get-key").into_owned())
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            providers = providers.child(card);
        }
        if let Some(error) = self.gifs.as_ref().and_then(|u| u.error.clone()) {
            providers = providers.child(
                div()
                    .debug_selector(|| "settings-gif-key-error".into())
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(error),
            );
        }

        let rating_seg = |this: &Self,
                          cx: &mut Context<Self>,
                          value: &'static str,
                          label: String,
                          selected: bool| {
            let el = segment(
                format!("settings-gif-rating-{value}"),
                label.clone(),
                selected,
                &colors,
            )
            .when(this.a11y, |el| el.a11y_radio(true, || label, selected));
            this.wire(el, cx, move |v, _, cx| {
                v.apply(GifChange::Rating(value), cx)
            })
        };
        let rating = segmented(
            [
                rating_seg(self, cx, "g", "G".into(), s.gifs.rating == "g"),
                rating_seg(self, cx, "pg", "PG".into(), s.gifs.rating == "pg"),
                rating_seg(self, cx, "pg-13", "PG-13".into(), s.gifs.rating == "pg-13"),
                rating_seg(self, cx, "r", "R".into(), s.gifs.rating == "r"),
            ],
            &colors,
        );
        let send_seg = |this: &Self,
                        cx: &mut Context<Self>,
                        value: GifSendAs,
                        id: &'static str,
                        label: String| {
            let on = s.gifs.send_as == value;
            let el = segment(id, label.clone(), on, &colors)
                .when(this.a11y, |el| el.a11y_radio(true, || label, on));
            this.wire(el, cx, move |v, _, cx| {
                v.apply(GifChange::SendAs(value), cx)
            })
        };
        let send = segmented(
            [
                send_seg(
                    self,
                    cx,
                    GifSendAs::Link,
                    "settings-gif-send-link",
                    t!(l, "settings-gif-send-link").into_owned(),
                ),
                send_seg(
                    self,
                    cx,
                    GifSendAs::Upload,
                    "settings-gif-send-upload",
                    t!(l, "settings-gif-send-upload").into_owned(),
                ),
            ],
            &colors,
        );
        let auto_on = s.plugins.auto_update;
        let auto_switch = self.wire(
            switch(
                "settings-plugins-auto-update",
                auto_on,
                &colors,
                tokens.switch_thumb,
            )
            .role(gpui::Role::Switch)
            .aria_label(t!(l, "settings-plugins-auto-update").into_owned())
            .aria_toggled(if auto_on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            }),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).plugins.auto_update;
                v.apply(GifChange::AutoUpdate(on), cx)
            },
        );
        let auto_update = div().pb(metrics::SPACE_5).child(settings_row(
            t!(l, "settings-plugins-auto-update").into_owned(),
            Some(
                t!(l, "settings-plugins-auto-update-help")
                    .into_owned()
                    .into(),
            ),
            div()
                .when(auto_on, |d| {
                    d.debug_selector(|| "settings-plugins-auto-update-on".into())
                })
                .child(auto_switch),
            &colors,
            subtle,
        ));
        let order = self.gif_order(&s, l, cx);
        let folder = self.gif_folder_row(&s, l, cx);
        let sending = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-gif-rating").into_owned(),
                Some(t!(l, "settings-gif-rating-help").into_owned().into()),
                rating,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-gif-send-as").into_owned(),
                Some(t!(l, "settings-gif-send-help").into_owned().into()),
                send,
                &colors,
                subtle,
            ));

        div()
            .flex()
            .flex_col()
            .child(
                // The title keeps its width; the buttons wrap under it when
                // the window is too narrow for one row.
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .child(div().flex_1().flex_none().child(Self::page_header(
                        t!(l, "settings-gif-title").into_owned(),
                        None,
                        &colors,
                    )))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(metrics::SPACE_5)
                            .ml_auto()
                            .child(self.browse_plugins_button(l, cx))
                            .child(self.open_plugins_folder_button(l, cx))
                            .child(self.install_from_file_button(l, cx)),
                    ),
            )
            // The subtitle under both, so the two buttons do not squeeze it
            // into a narrow column at the window's minimum width.
            .child(
                div()
                    .pt(metrics::SPACE_2)
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-gif-subtitle").into_owned()),
            )
            .children(
                self.gifs
                    .as_ref()
                    .and_then(|u| u.file_error.clone())
                    .map(|error| {
                        div()
                            .id("settings-plugins-file-error")
                            .debug_selector(|| "settings-plugins-file-error".into())
                            .role(gpui::Role::Alert)
                            .pt(metrics::SPACE_3)
                            .text_size(metrics::font_size_sm())
                            .text_color(cx.theme().status().warning)
                            .child(error)
                    }),
            )
            .child(div().h(metrics::SPACE_4))
            .child(auto_update)
            .children(self.local_plugins_section(l, cx))
            .child(Self::section(
                l,
                "settings-plugin-renderer-heading",
                "settings-plugin-renderer-desc",
                self.github_card(window, l, &s, cx),
                true,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-gif-providers-title",
                "settings-gif-providers-desc",
                providers.child(order).child(folder).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_3)
                        .pt(metrics::SPACE_5)
                        .child(
                            div()
                                .text_size(metrics::font_size_sm())
                                .font_weight(metrics::font_weight_semibold())
                                .child(t!(l, "settings-gif-send-title").into_owned()),
                        )
                        .child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(subtle)
                                .child(t!(l, "settings-gif-send-desc").into_owned()),
                        )
                        .child(sending),
                ),
                false,
                cx,
            ))
            .pb(metrics::SPACE_8)
    }

    /// An installed card's "v1.2.0" and, when the catalog is newer, its
    /// "Update to x.y.z" chip, which runs the install consent flow
    /// (`settings-<card>-<id>-version` and `-update`).
    fn plugin_version(
        &self,
        id: &str,
        listing: Option<&Listing>,
        card: InstallCard,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> (Option<gpui::Div>, Option<gpui::Stateful<gpui::Div>>) {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let prefix = match card {
            InstallCard::Github => "settings-plugin",
            _ => "settings-gif",
        };
        let version = listing.and_then(|x| x.installed.as_ref()).map(|v| {
            let selector = format!("{prefix}-{id}-version");
            div()
                .debug_selector(move || selector.clone())
                .flex_none()
                .text_size(metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .child(t!(l, "settings-gif-version", version = v.to_string()).into_owned())
        });
        // No Update chip while the signed index is expired: it would refuse.
        let expired = cx
            .try_global::<PluginManager>()
            .is_some_and(|m| m.index_expired());
        let update = listing
            .filter(|x| x.outdated() && !expired)
            .and_then(|x| x.latest.as_ref())
            .map(|latest| {
                let selector = format!("{prefix}-{id}-update");
                let target = id.to_owned();
                let state = self.install_state(id);
                let spinner = (state == InstallState::Busy).then(|| {
                    components::Spinner::new(
                        format!("{selector}-spinner"),
                        t!(l, "plugin-install-working").into_owned(),
                        metrics::ICON_SIZE_SM,
                    )
                    .color(tokens.accent_soft_text)
                });
                let chip = div()
                    .id(gpui::SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(metrics::text_rows(
                        metrics::SPACE_7,
                        &[metrics::font_size_2xs()],
                    ))
                    .px(metrics::SPACE_3)
                    .rounded(metrics::radius_full())
                    .bg(colors.accent_soft)
                    .text_color(tokens.accent_soft_text)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .gap(metrics::SPACE_3)
                    .role(gpui::Role::Button)
                    .when(state == InstallState::Idle, |d| {
                        d.cursor_pointer().tab_stop(true).focusable()
                    })
                    .when(self.a11y, |el| {
                        let name = t!(l, "settings-gif-update", version = latest.to_string());
                        el.aria_label(name.into_owned())
                    })
                    .children(spinner)
                    .child(t!(l, "settings-gif-update", version = latest.to_string()).into_owned());
                if state == InstallState::Idle {
                    self.wire(chip, cx, move |v, window, cx| {
                        if cx.try_global::<PluginManager>().is_some() {
                            v.ask_install(target.clone(), card, None, window, cx);
                        }
                    })
                } else {
                    chip
                }
            });
        (version, update)
    }

    /// The picker's tabs in `gifs.providers` order (board SettingsPlugins,
    /// "GIF providers · tab order"): each row moves up or down one place.
    fn gif_order(&self, s: &Settings, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let shown: Vec<(String, String)> = s
            .gifs
            .providers
            .iter()
            .filter_map(|id| provider_title(id, l).map(|t| (id.clone(), t)))
            .collect();
        let last = shown.len().saturating_sub(1);
        let mut list = div()
            .debug_selector(|| "settings-gif-order".into())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2);
        for (i, (id, title)) in shown.into_iter().enumerate() {
            let arrow = |delta: isize, cx: &mut Context<Self>| -> gpui::AnyElement {
                let edge = if delta < 0 { i == 0 } else { i == last };
                if edge {
                    // Keeps the column of arrows aligned.
                    return div()
                        .flex_none()
                        .size(metrics::LAYOUT_ICON_BUTTON_SM)
                        .into_any_element();
                }
                let (icon, word, label) = if delta < 0 {
                    (
                        components::icon::IconName::ArrowUp,
                        "up",
                        t!(l, "settings-gif-order-up", title = title.clone()).into_owned(),
                    )
                } else {
                    (
                        components::icon::IconName::ArrowDown,
                        "down",
                        t!(l, "settings-gif-order-down", title = title.clone()).into_owned(),
                    )
                };
                let view = cx.entity().downgrade();
                let target = id.clone();
                let selector = format!("settings-gif-order-{id}-{word}");
                components::controls::icon_button_sized(
                    selector.clone(),
                    icon,
                    label,
                    components::controls::IconButtonSize::Small,
                    &colors,
                    move |_, cx| {
                        view.update(cx, |v, cx| {
                            let now = v.settings(cx).gifs.providers;
                            let moved = move_provider(&now, &target, delta);
                            if moved != now {
                                v.apply(GifChange::Providers(moved), cx);
                            }
                        })
                        .ok();
                    },
                )
                .debug_selector(move || selector.clone())
                .into_any_element()
            };
            let up = arrow(-1, cx);
            let down = arrow(1, cx);
            let selector = id.clone();
            list = list.child(
                div()
                    .debug_selector(move || format!("settings-gif-order-{selector}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_1)
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(colors.surface_background)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child((i + 1).to_string()),
                    )
                    .child(up)
                    .child(down),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .pt(metrics::SPACE_5)
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .child(t!(l, "settings-gif-order-title").into_owned()),
            )
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(t!(l, "settings-gif-order-desc").into_owned()),
            )
            .child(list)
    }

    /// The My GIFs folder: its path (or none), Choose… and Clear.
    fn gif_folder_row(
        &self,
        s: &Settings,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let folder = s.gifs.folder.clone().filter(|f| !f.trim().is_empty());
        let code_font = components::live_settings::code_font(cx);
        let path = div()
            .debug_selector(|| "settings-gif-folder-path".into())
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .min_w_0()
            .w(metrics::LAYOUT_FIELD_MD)
            .min_h(metrics::SPACE_10)
            .px(metrics::SPACE_5)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_control)
            .bg(colors.surface_background)
            .text_size(metrics::font_size_sm())
            .child(
                components::icon::Icon::new(components::icon::IconName::Folder)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            )
            .child(match &folder {
                Some(f) => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(code_font)
                    .child(f.clone()),
                None => div()
                    .flex_1()
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "settings-gif-folder-none").into_owned()),
            });
        let choose = self.wire(
            compact(button(
                "settings-gif-folder-choose",
                t!(l, "settings-gif-folder-choose").into_owned(),
                ButtonKind::Secondary,
                true,
                &colors,
            ))
            .debug_selector(|| "settings-gif-folder-choose".into()),
            cx,
            |v, _, cx| v.pick_gif_folder(cx),
        );
        let clear = folder.is_some().then(|| {
            self.wire(
                compact(button(
                    "settings-gif-folder-clear",
                    t!(l, "settings-gif-folder-clear").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .debug_selector(|| "settings-gif-folder-clear".into()),
                cx,
                |v, _, cx| v.apply(GifChange::Folder(None), cx),
            )
        });
        div().pt(metrics::SPACE_3).child(settings_row(
            t!(l, "settings-gif-folder").into_owned(),
            Some(t!(l, "settings-gif-folder-help").into_owned().into()),
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(metrics::SPACE_2)
                .child(path)
                .child(
                    div()
                        .flex()
                        .gap(metrics::SPACE_3)
                        .child(choose)
                        .children(clear),
                ),
            &colors,
            tokens.text_subtle,
        ))
    }

    /// Asks for the My GIFs folder and writes `gifs.folder`.
    fn pick_gif_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(dir) = paths.into_iter().next()
            {
                let folder = dir.to_string_lossy().into_owned();
                this.update(cx, |v, cx| v.apply(GifChange::Folder(Some(folder)), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// "Browse plugins": opens the plugin browser over this page.
    fn browse_plugins_button(
        &self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        self.wire(
            components::controls::small_button_with_icon(
                "settings-plugins-browse",
                components::icon::IconName::Plug,
                t!(l, "settings-plugins-browse").into_owned(),
                components::controls::ButtonKind::Secondary,
                &colors,
            )
            .flex_none()
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-plugins-browse").into_owned())
            })
            .debug_selector(|| "settings-plugins-browse".into()),
            cx,
            |v, _, cx| v.open_plugin_browser(cx),
        )
    }

    /// "Install from file…" (board SettingsPlugins): picks a `.parlaclientplugin`
    /// and shows the install dialog for it, marked as an unverified file.
    fn install_from_file_button(
        &self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        let state = self.file_install_state();
        let button = file_install_button(
            "settings-plugins-install-file",
            components::icon::IconName::Upload,
            ButtonKind::Primary,
            state,
            l,
            &colors,
        );
        if state == InstallState::Idle {
            self.wire(button, cx, |v, window, cx| v.pick_plugin_file(window, cx))
        } else {
            button
        }
    }

    /// The "Installed from files" section: one card per local plugin with
    /// its name, version, the "Local file" source and Uninstall. `None` when
    /// there are none.
    fn local_plugins_section(
        &self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let local = cx.try_global::<PluginManager>()?.local_plugins();
        if local.is_empty() {
            return None;
        }
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let mut list = div().flex().flex_col().gap(metrics::SPACE_5);
        for p in local {
            let id = p.id.clone();
            let card_selector = id.clone();
            let button_selector = id.clone();
            let version_selector = id.clone();
            let uninstall = self.wire(
                compact(button(
                    format!("settings-local-{id}-uninstall"),
                    t!(l, "settings-gif-uninstall").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .debug_selector(move || format!("settings-local-{button_selector}-uninstall")),
                cx,
                move |v, _, cx| v.uninstall_local(&id, cx),
            );
            list = list.child(
                div()
                    .debug_selector(move || format!("settings-local-{card_selector}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .p(metrics::SPACE_5)
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(colors.surface_background)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::font_size_md())
                            .font_weight(metrics::font_weight_semibold())
                            .child(p.name),
                    )
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("settings-local-{version_selector}-version")
                            })
                            .flex_none()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(
                                t!(l, "settings-plugins-local-version", version = p.version)
                                    .into_owned(),
                            ),
                    )
                    .child(tag(
                        t!(l, "settings-plugins-local-source").into_owned(),
                        tokens.warning_soft,
                        colors.text,
                    ))
                    .child(uninstall),
            );
        }
        Some(Self::section(
            l,
            "settings-plugins-local-heading",
            "settings-plugins-local-desc",
            list,
            false,
            cx,
        ))
    }

    /// Why the last "Install from file…" failed, if it did (the Plugins
    /// page and the plugin store both show it).
    pub(super) fn plugin_file_error(&self) -> Option<String> {
        self.gifs.as_ref().and_then(|u| u.file_error.clone())
    }

    /// How the install controls of official plugin `id` stand now.
    pub(super) fn install_state(&self, id: &str) -> InstallState {
        match &self.install_busy {
            None => InstallState::Idle,
            Some(InstallBusy::Plugin(busy)) if busy == id => InstallState::Busy,
            Some(_) => InstallState::Blocked,
        }
    }

    /// How the Install from file controls stand now.
    pub(super) fn file_install_state(&self) -> InstallState {
        match &self.install_busy {
            None => InstallState::Idle,
            Some(InstallBusy::File) => InstallState::Busy,
            Some(_) => InstallState::Blocked,
        }
    }

    /// Opens the file picker; the chosen package is staged (no checksum) and
    /// its install dialog shown. Nothing is installed until Install.
    pub(super) fn pick_plugin_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.file_error = Some(t!(l, "settings-plugins-file-failed").into_owned());
            cx.notify();
            return;
        };
        if self.plugin_install.is_some() || self.install_busy.is_some() {
            return;
        }
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let handle = crate::runtime::handle(cx);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let started = this.update(cx, |v, cx| {
                if v.install_busy.is_some() {
                    return false;
                }
                v.install_busy = Some(InstallBusy::File);
                cx.notify();
                true
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            let future = {
                let manager = manager.clone();
                async move { manager.prepare_file_install(&path).await }
            };
            let result = match handle {
                Some(handle) => handle
                    .spawn(future)
                    .await
                    .unwrap_or(Err(FileInstallError::Failed)),
                None => future.await,
            };
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |v, cx| {
                    v.install_busy = None;
                    match result {
                        Ok(consent) => {
                            v.gifs.get_or_insert_with(GifUi::new).file_error = None;
                            let id = consent.summary.id.as_str().to_owned();
                            v.show_install(id, InstallCard::File, &consent, window, cx);
                        }
                        Err(e) => {
                            let l = i18n::gpui::localizer(cx);
                            v.gifs.get_or_insert_with(GifUi::new).file_error =
                                Some(file_error_text(&l, e));
                            cx.notify();
                        }
                    }
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    /// Uninstall on a local plugin's card.
    fn uninstall_local(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        let plugins = self.settings(cx).plugins;
        let id = id.to_owned();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = async move { manager.uninstall(&id, &plugins).await };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    Err(components::gif_picker::GifError::Failed(e.to_string()))
                }),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                let l = i18n::gpui::localizer(cx);
                v.gifs.get_or_insert_with(GifUi::new).file_error = result
                    .is_err()
                    .then(|| t!(l, "settings-plugin-uninstall-failed").into_owned());
                if result.is_ok() {
                    plugin_runtime::plugins_changed(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// "Open plugins folder": the folder beside settings.json where plugins
    /// are installed, made when missing (board SettingsPlugins).
    fn open_plugins_folder_button(
        &self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let settings_file = self.path.clone();
        components::controls::on_activate_app(
            components::controls::small_button_with_icon(
                "settings-open-plugins-folder",
                components::icon::IconName::Folder,
                t!(l, "settings-open-plugins-folder").into_owned(),
                components::controls::ButtonKind::Secondary,
                &colors,
            )
            .flex_none()
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-open-plugins-folder").into_owned())
            })
            .debug_selector(|| "settings-open-plugins-folder".into()),
            move |_, cx| match super::plugins_folder(&settings_file) {
                Ok(dir) => cx.reveal_path(&dir),
                Err(e) => crate::log::warn(&format!("plugins folder: {e}")),
            },
        )
    }

    /// The blocked block of plugin `id`: "<Name> was turned off", the
    /// index's reason and, when it links one, an advisory link. There is no
    /// switch and no override: the signed index decides.
    fn blocked_block(
        &self,
        id: &str,
        name: &str,
        block: &PluginBlock,
        l: &i18n::Localizer,
        cx: &gpui::App,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let reason = if block.reason.is_empty() {
            t!(l, "plugin-blocked-card-no-reason").into_owned()
        } else {
            block.reason.clone()
        };
        let title = gpui::SharedString::from(
            t!(l, "plugin-blocked-card-title", name = name.to_owned()).into_owned(),
        );
        let link = block.advisory.clone().map(|url| {
            let link_id = format!("settings-plugin-{id}-blocked-advisory");
            let selector = link_id.clone();
            div()
                .id(link_id)
                .debug_selector(move || selector.clone())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(move |s| s.shadow(components::controls::ring(&colors)))
                .role(gpui::Role::Link)
                .aria_label(
                    t!(
                        l,
                        "plugin-blocked-card-advisory-label",
                        name = name.to_owned()
                    )
                    .into_owned(),
                )
                .rounded(metrics::radius_sm())
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_accent)
                .hover(|s| s.underline())
                .child(t!(l, "plugin-blocked-card-advisory").into_owned())
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let selector = id.to_owned();
        div()
            .id(format!("settings-plugin-{id}-blocked"))
            .debug_selector(move || format!("settings-plugin-{selector}-blocked"))
            .role(gpui::Role::Group)
            .aria_label(title.clone())
            .flex()
            .items_start()
            .gap(metrics::SPACE_5)
            .pt(metrics::SPACE_5)
            .border_t(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::LAYOUT_ICON_TILE)
                    .rounded(metrics::radius_md())
                    .bg(if block.malicious {
                        tokens.danger_soft
                    } else {
                        tokens.warning_soft
                    })
                    .child(
                        components::icon::Icon::new(components::icon::IconName::Shield)
                            .size(metrics::ICON_SIZE_MD)
                            .color(if block.malicious {
                                theme.status().error
                            } else {
                                theme.status().warning
                            }),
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
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(colors.text_muted)
                            .child(reason),
                    )
                    .children(block.malicious.then(|| {
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(theme.status().error)
                            .child(t!(l, "plugin-blocked-card-malicious").into_owned())
                    }))
                    .children(link),
            )
    }

    /// The stopped block of plugin `id` (board ErrorStates, "Plugin crashed"):
    /// "<Name> stopped", why, and View log, Disable and Restart.
    fn stopped_block(
        &self,
        id: &str,
        name: &str,
        stop: &PluginStop,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let view_log = components::controls::on_activate_app(
            compact(button(
                format!("settings-plugin-{id}-view-log"),
                t!(l, "plugin-stopped-view-log").into_owned(),
                ButtonKind::Secondary,
                true,
                &colors,
            ))
            .debug_selector({
                let id = id.to_owned();
                move || format!("settings-plugin-{id}-view-log")
            }),
            |_, cx| cx.reveal_path(&crate::log::path_in(&settings::paths::data_dir())),
        );
        let disable_id = id.to_owned();
        let disable = self.wire(
            compact(button(
                format!("settings-plugin-{id}-disable"),
                t!(l, "plugin-stopped-disable").into_owned(),
                ButtonKind::Secondary,
                true,
                &colors,
            ))
            .debug_selector({
                let id = id.to_owned();
                move || format!("settings-plugin-{id}-disable")
            }),
            cx,
            move |v, _, cx| {
                // The same write as the card's switch; the stop is then moot.
                v.apply(GifChange::Enabled(disable_id.clone(), false), cx);
                forget_stop(&disable_id, cx);
                cx.notify();
            },
        );
        let restart_id = id.to_owned();
        let restart = self.wire(
            compact(button(
                format!("settings-plugin-{id}-restart"),
                t!(l, "plugin-stopped-restart").into_owned(),
                ButtonKind::Primary,
                true,
                &colors,
            ))
            .debug_selector({
                let id = id.to_owned();
                move || format!("settings-plugin-{id}-restart")
            }),
            cx,
            move |_, _, cx| {
                if let Some(manager) = cx.try_global::<PluginManager>().cloned() {
                    manager.restart(&restart_id);
                }
                forget_stop(&restart_id, cx);
                cx.notify();
            },
        );
        let selector = id.to_owned();
        div()
            .id(format!("settings-plugin-{id}-stopped"))
            .debug_selector(move || format!("settings-plugin-{selector}-stopped"))
            .role(gpui::Role::Alert)
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .pt(metrics::SPACE_5)
            .border_t(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_5)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(metrics::LAYOUT_ICON_TILE)
                            .rounded(metrics::radius_md())
                            .bg(tokens.warning_soft)
                            .child(
                                components::icon::Icon::new(components::icon::IconName::Alert)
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
                                    .text_size(metrics::font_size_sm())
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(
                                        t!(l, "plugin-stopped-title", name = name.to_owned())
                                            .into_owned(),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(metrics::font_size_xs())
                                    .text_color(colors.text_muted)
                                    .child(stop_reason(stop, l)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(metrics::SPACE_3)
                    .child(view_log)
                    .child(disable)
                    .child(restart),
            )
    }

    /// The key field of provider `id`, made once.
    fn gif_input(
        &mut self,
        id: &str,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let ui = self.gifs.get_or_insert_with(GifUi::new);
        if let Some(input) = ui.inputs.get(id) {
            return input.clone();
        }
        let input = cx.new(TextInput::new);
        let placeholder = t!(l, "settings-gif-key-placeholder").into_owned();
        input.update(cx, |t, _| {
            t.set_masked(true);
            t.set_single_line(true);
            t.set_placeholder(placeholder);
        });
        ui.inputs.insert(id.to_owned(), input.clone());
        input
    }

    /// The GitHub plugin's card: install controls, the `gh` path and status,
    /// the plugin's own settings once installed, and the permission block that
    /// is shown both before and after install. The manifest is the source of
    /// every shape, pattern, default and range on the card.
    fn github_card(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        s: &Settings,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let code_font = components::live_settings::code_font(cx);
        // A pinned state is the card's source of truth, ahead of the manager;
        // the app without one keeps asking the manager what is installed.
        let pinned = cx.try_global::<GithubExecState>().cloned();
        let (installed, unavailable) = match &pinned {
            Some(state) => (state.installed, false),
            None => github_state(s, cx),
        };
        let enabled = match &pinned {
            Some(state) => state.enabled,
            None => s.plugins.entry(GH_PLUGIN).is_some_and(|e| e.enabled),
        };
        let manifest = cx
            .try_global::<PluginManager>()
            .and_then(|m| m.installed_manifest(GH_PLUGIN))
            .or_else(|| official::manifest(GH_PLUGIN));
        // A renderer that talks to GitHub over HTTPS has no local program to
        // find or grant. Its card shows the network grant instead of a path.
        let runs_programs = manifest
            .as_ref()
            .is_some_and(|m| !m.capabilities.exec.is_empty());

        let toggle_id = GH_PLUGIN.to_owned();
        let toggle = switch(
            "settings-plugin-github-enabled",
            enabled,
            &colors,
            themes::parla_tokens(cx.theme()).switch_thumb,
        )
        .when(self.a11y, |el| {
            el.a11y_switch(true, || gh_text(l, "settings-title"), enabled)
        });
        let enabled_control = if installed {
            self.wire(toggle, cx, move |v, _, cx| {
                let now = v
                    .settings(cx)
                    .plugins
                    .entry(&toggle_id)
                    .is_some_and(|e| e.enabled);
                v.apply(GifChange::Enabled(toggle_id.clone(), !now), cx)
            })
        } else {
            toggle
                .tab_stop(false)
                .opacity(colors.opacity.disabled.unwrap_or(0.5))
        };

        // Without a pinned state the resolver reads the same settings file the
        // controls write. Its answer is the path that will be granted and run,
        // never a guess.
        let (resolved, path_problem) = if runs_programs {
            match &pinned {
                Some(state) => (state.detected.clone(), state.path_problem),
                None => {
                    let resolver = ExecResolver::new(&self.path);
                    match resolver.user_path(GH_PLUGIN, GH_PROGRAM) {
                        UserPath::Found(path) => (Some(path), None),
                        UserPath::Invalid(problem) => (None, Some(problem)),
                        UserPath::None => (resolver.resolve(GH_PLUGIN, GH_PROGRAM), None),
                    }
                }
            }
        } else {
            (None, None)
        };
        let install_ready = !runs_programs || resolved.is_some();
        let manage: gpui::AnyElement = if unavailable {
            tag(
                t!(l, "settings-plugin-no-package").into_owned(),
                tokens.warning_soft,
                colors.text,
            )
            .into_any_element()
        } else if installed {
            self.wire(
                compact(button(
                    "settings-plugin-github-uninstall",
                    t!(l, "settings-plugin-uninstall").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .debug_selector(|| "settings-plugin-github-uninstall".into()),
                cx,
                |v, _, cx| v.uninstall_github(cx),
            )
            .into_any_element()
        } else {
            // The selector names the state as well as the control: a test can
            // check that Install is disabled before gh exists and enabled
            // after it does, without inspecting a rendered colour.
            let install_state = self.install_state(GH_PLUGIN);
            let button = install_button(
                "settings-plugin-github-install".to_owned(),
                t!(l, "settings-plugin-install").into_owned(),
                ButtonKind::Primary,
                install_ready,
                install_state,
                if install_ready {
                    "-enabled"
                } else {
                    "-disabled"
                },
                l,
                &colors,
            );
            if install_state == InstallState::Idle && install_ready {
                self.wire(button, cx, |v, window, cx| v.install_github(window, cx))
                    .into_any_element()
            } else {
                button.into_any_element()
            }
        };

        // The exec path is an ordinary setting. Show what is in the file (or
        // the pending edit), except while the user is typing in the field.
        let current = match &pinned {
            Some(state) => state.user_path.clone(),
            None => s
                .plugins
                .entry(GH_PLUGIN)
                .and_then(|e| e.exec.get(GH_PROGRAM))
                .cloned()
                .unwrap_or_default(),
        };
        let input = self.gh_input(l, &current, cx);
        let focused = input.focus_handle(cx).is_focused(window);
        let dirty = self.gifs.as_ref().is_some_and(|u| u.gh_dirty);
        // A committed setting is the field's value again; an uncommitted edit
        // stays put even when clicking Save takes focus away from the field.
        if !focused && !dirty && input.read(cx).text() != current {
            let value = current.clone();
            input.update(cx, |t, cx| t.set_text(&value, cx));
        }
        let path_field = div()
            .debug_selector(|| "settings-plugin-gh-path".into())
            .flex()
            .items_center()
            .flex_1()
            // A narrow window wraps the buttons under the field instead of
            // squeezing it to nothing.
            .min_w(metrics::LAYOUT_FIELD_MD)
            .h(metrics::ruled_rows(
                metrics::LAYOUT_INPUT_MIN,
                &[metrics::font_size_md()],
                metrics::border_width_hairline() * 2.0,
            ))
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_1)
            .overflow_hidden()
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(if focused {
                gpui::transparent_black()
            } else {
                tokens.border_control
            })
            .bg(colors.surface_background)
            .text_size(metrics::font_size_md())
            .when(focused, |d| d.shadow(components::controls::ring(&colors)))
            .child(div().flex_1().min_w_0().overflow_hidden().child(input));
        let save = self.wire(
            compact(button(
                "settings-plugin-gh-save",
                gh_text(l, "exec-save"),
                ButtonKind::Primary,
                true,
                &colors,
            ))
            .debug_selector(|| "settings-plugin-gh-save".into()),
            cx,
            |v, _, cx| v.save_gh_path(cx),
        );
        let clear = self.wire(
            compact(button(
                "settings-plugin-gh-clear",
                gh_text(l, "exec-clear"),
                ButtonKind::Secondary,
                !current.is_empty(),
                &colors,
            ))
            .debug_selector(|| "settings-plugin-gh-clear".into()),
            cx,
            |v, _, cx| v.clear_gh_path(cx),
        );
        let path_controls = div()
            .debug_selector(|| "settings-plugin-gh-path-row".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_3)
            .w_full()
            .child(path_field)
            .child(save)
            .child(clear);
        // An edit refused by Save, else why the saved path is unusable.
        let path_error = self
            .gifs
            .as_ref()
            .and_then(|u| u.path_error.clone())
            .or_else(|| path_problem.map(|p| path_problem_text(l, p)))
            .unwrap_or_default();
        let path_block = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_1)
                    .child(
                        div()
                            .debug_selector(|| "settings-plugin-gh-path-label".into())
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(gh_text(l, "exec-label")),
                    )
                    .child(
                        div()
                            .debug_selector(|| "settings-plugin-gh-path-help".into())
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child(gh_text(l, "exec-help")),
                    ),
            )
            .child(path_controls)
            .when(!path_error.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "settings-plugin-gh-path-error".into())
                        .text_size(metrics::font_size_xs())
                        .text_color(cx.theme().status().warning)
                        .child(path_error),
                )
            });

        // Show the actual absolute path the plugin will be allowed to run.
        // A short tag; when gh is missing, a wrapping line under it says
        // what to do (Install stays disabled until then).
        let status = match (&resolved, path_problem) {
            (Some(_), _) => gh_text(l, "gh-status-found"),
            (None, Some(_)) => gh_text(l, "gh-status-invalid"),
            (None, None) => gh_text(l, "gh-status-not-found"),
        };
        let missing_hint =
            (resolved.is_none() && path_problem.is_none()).then(|| gh_text(l, "gh-status-missing"));
        let status_row = div()
            .debug_selector(|| "settings-plugin-gh-status".into())
            .flex()
            .items_center()
            .gap(metrics::SPACE_2)
            .child(tag(
                status,
                if resolved.is_some() {
                    tokens.success_soft
                } else {
                    tokens.warning_soft
                },
                colors.text,
            ))
            .children(resolved.as_ref().map(|path| {
                div()
                    .font_family(code_font.clone())
                    .text_size(metrics::font_size_xs())
                    .child(path.display().to_string())
            }));
        let status_row = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .child(status_row)
            .children(missing_hint.map(|hint| {
                div()
                    .debug_selector(|| "settings-plugin-gh-missing-hint".into())
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(hint)
            }));

        // The three declared settings, read from the installed manifest. The
        // ids in the catalog choose the translated labels; values and bounds
        // come only from the manifest.
        let mut setting_rows: Vec<AnyElement> = Vec::new();
        if installed && let Some(manifest) = manifest.as_ref() {
            for spec in &manifest.settings {
                match spec.key.as_str() {
                    "auto_expand" | "show_code" => {
                        let label = if spec.key == "auto_expand" {
                            gh_text(l, "setting-auto-expand")
                        } else {
                            gh_text(l, "setting-show-code")
                        };
                        let key = spec.key.clone();
                        let default = manifest_default_bool(spec);
                        let on = config_bool(s, &key, default);
                        let el = self.wire(
                            switch(
                                format!("settings-plugin-gh-{key}"),
                                on,
                                &colors,
                                tokens.switch_thumb,
                            )
                            .when(self.a11y, |el| el.a11y_switch(true, || label.clone(), on)),
                            cx,
                            move |v, _, cx| {
                                let now = config_bool(&v.settings(cx), &key, default);
                                v.apply(PluginChange::config_bool(GH_PLUGIN, &key, !now), cx);
                            },
                        );
                        setting_rows.push(
                            settings_row(label, None, el, &colors, subtle).into_any_element(),
                        );
                    }
                    "max_lines" => {
                        let (min, max) = manifest_bounds(spec).unwrap_or((5, 200));
                        let default = manifest_default_int(spec);
                        let value = config_int(s, &spec.key, default, min, max);
                        let key = spec.key.clone();
                        let dec = self.wire(
                            stepper_button(
                                "settings-plugin-gh-max-lines-dec",
                                "\u{2212}".to_string(),
                                gh_text(l, "setting-max-lines-decrease"),
                                value > min,
                                &colors,
                            ),
                            cx,
                            {
                                let key = key.clone();
                                move |v, _, cx| {
                                    let current =
                                        config_int(&v.settings(cx), &key, default, min, max);
                                    if let Some(change) = PluginChange::config_int(
                                        GH_PLUGIN,
                                        &key,
                                        current - 1,
                                        min,
                                        max,
                                    ) {
                                        v.apply(change, cx);
                                    }
                                }
                            },
                        );
                        let inc = self.wire(
                            stepper_button(
                                "settings-plugin-gh-max-lines-inc",
                                "+".to_string(),
                                gh_text(l, "setting-max-lines-increase"),
                                value < max,
                                &colors,
                            ),
                            cx,
                            move |v, _, cx| {
                                let current = config_int(&v.settings(cx), &key, default, min, max);
                                if let Some(change) =
                                    PluginChange::config_int(GH_PLUGIN, &key, current + 1, min, max)
                                {
                                    v.apply(change, cx);
                                }
                            },
                        );
                        setting_rows.push(
                            settings_row(
                                gh_text(l, "setting-max-lines"),
                                None,
                                stepper(
                                    dec,
                                    value.to_string(),
                                    String::new(),
                                    inc,
                                    &colors,
                                    subtle,
                                    tokens.bg_sunken,
                                    components::live_settings::code_font(cx),
                                ),
                                &colors,
                                subtle,
                            )
                            .into_any_element(),
                        );
                    }
                    _ => {}
                }
            }
        }

        let exec_lines = manifest
            .as_ref()
            .map(|m| github_exec_lines(m))
            .unwrap_or_default();
        let write_lines = manifest
            .as_ref()
            .map(|m| github_exec_write_lines(m, &gh_text(l, "gh-your-text")))
            .unwrap_or_default();
        let writes_tone = cx.theme().status().warning;
        let pattern_lines = manifest
            .as_ref()
            .map(|m| github_pattern_lines(m))
            .unwrap_or_default();
        let panel = manifest.as_ref().is_some_and(|m| m.capabilities.panel);
        let clipboard = manifest
            .as_ref()
            .is_some_and(|m| m.capabilities.clipboard_write);
        let permission_block = div()
            .debug_selector(|| "settings-plugin-gh-permissions".into())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .when(runs_programs, |d| {
                d.child(
                    div()
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .child(gh_text(l, "gh-permissions-heading")),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(gh_text(l, "gh-gh-line")),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .font_family(code_font.clone())
                        .text_size(metrics::font_size_xs())
                        .children(
                            exec_lines
                                .iter()
                                .map(|line| div().child(line.clone()))
                                .collect::<Vec<_>>(),
                        ),
                )
            })
            .when(!runs_programs, |d| {
                d.child(
                    div()
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .child(gh_text(l, "network-heading")),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(gh_text(l, "network-line")),
                )
            })
            // What it can post: its own group after the reads, marked with
            // the tone the card uses for what needs the user's attention.
            .when(!write_lines.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(|| "settings-plugin-gh-writes".into())
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_2)
                        .child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .font_weight(metrics::font_weight_medium())
                                .text_color(writes_tone)
                                .child(gh_text(l, "gh-writes-line")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .font_family(code_font.clone())
                                .text_size(metrics::font_size_xs())
                                .children(
                                    write_lines
                                        .iter()
                                        .map(|line| div().child(line.clone()))
                                        .collect::<Vec<_>>(),
                                ),
                        ),
                )
            })
            .when(!runs_programs, |d| {
                d.child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .text_color(writes_tone)
                        .child(gh_text(l, "network-writes")),
                )
            })
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_medium())
                    .child(gh_text(l, "gh-patterns-heading")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .font_family(code_font.clone())
                    .text_size(metrics::font_size_xs())
                    .children(
                        pattern_lines
                            .iter()
                            .map(|line| div().child(line.clone()))
                            .collect::<Vec<_>>(),
                    ),
            )
            .when(panel, |d| {
                d.child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(gh_text(l, "gh-panel")),
                )
            })
            .when(clipboard, |d| {
                d.child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(gh_text(l, "gh-clipboard")),
                )
            });

        let listings = super::plugin_browser::listings(&self.path, l, cx);
        let gh_listing = listings
            .iter()
            .find(|x| x.id == GH_PLUGIN)
            .filter(|x| installed && x.installed.is_some());
        let (gh_version, gh_update) =
            self.plugin_version(GH_PLUGIN, gh_listing, InstallCard::Github, l, cx);
        let gh_versions = self.version_controls(gh_listing, InstallCard::Github, window, l, cx);
        let block = plugin_block(GH_PLUGIN, cx).filter(|_| installed);
        let blocked = block.as_ref().map(|b| {
            let name = gh_text(l, "settings-title");
            self.blocked_block(GH_PLUGIN, &name, b, l, cx)
        });
        let stopped = plugin_stop(GH_PLUGIN, cx)
            .filter(|_| installed && block.is_none())
            .map(|stop| {
                let name = gh_text(l, "settings-title");
                self.stopped_block(GH_PLUGIN, &name, &stop, l, cx)
            });
        let mut card = div()
            .debug_selector(|| "settings-plugin-github-card".into())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .p(metrics::SPACE_5)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_x(metrics::SPACE_3)
                            .gap_y(metrics::SPACE_1)
                            .child(
                                div()
                                    .text_size(metrics::font_size_md())
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(gh_text(l, "settings-title")),
                            )
                            .children(gh_version)
                            .children(gh_update),
                    )
                    .child(manage),
            )
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(gh_text(l, "settings-description")),
            )
            .children(blocked)
            .children(stopped)
            .children(gh_versions)
            // A blocked plugin has no switch: the index turned it off.
            .children(block.is_none().then(|| {
                settings_row(
                    t!(l, "settings-plugin-enabled").into_owned(),
                    None,
                    enabled_control,
                    &colors,
                    subtle,
                )
            }))
            .when(runs_programs, |d| d.child(path_block).child(status_row))
            .children(setting_rows)
            .child(permission_block);
        if let Some(error) = self.gifs.as_ref().and_then(|u| u.plugin_error.clone()) {
            card = card.child(
                div()
                    .debug_selector(|| "settings-plugin-github-error".into())
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(error),
            );
        }
        card
    }

    /// The GitHub renderer's `gh` field, made once like the API key fields.
    fn gh_input(
        &mut self,
        l: &i18n::Localizer,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let ui = self.gifs.get_or_insert_with(GifUi::new);
        if let Some(input) = &ui.gh {
            return input.clone();
        }
        let input = cx.new(TextInput::new);
        let placeholder = gh_text(l, "exec-placeholder");
        input.update(cx, |t, cx| {
            t.set_single_line(true);
            t.set_placeholder(placeholder);
            t.set_text(value, cx);
        });
        // Only the user's own typing makes the field dirty. Our own
        // `set_text` calls carry `user_edit == false` and must not.
        let sub = cx.subscribe(&input, |v, input, _: &TextInputEvent, cx| {
            if input.read(cx).user_edit() {
                if let Some(ui) = v.gifs.as_mut() {
                    ui.gh_dirty = true;
                    ui.path_error = None;
                }
                cx.notify();
            }
        });
        ui._gh_sub = Some(sub);
        ui.gh = Some(input.clone());
        input
    }

    fn save_gh_path(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.gifs.as_ref().and_then(|u| u.gh.clone()) else {
            return;
        };
        let value = input.read(cx).text().trim().to_owned();
        // Validate with the same rules the resolver uses. A bad path changes
        // nothing at all, including the previous valid override.
        if let UserPath::Invalid(problem) = UserPath::check(&value) {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.path_error = Some(path_problem_text(&l, problem));
            cx.notify();
            return;
        }
        self.apply(PluginChange::exec(GH_PLUGIN, GH_PROGRAM, value.clone()), cx);
        if let Some(ui) = self.gifs.as_mut() {
            ui.path_error = None;
            ui.gh_dirty = false;
        }
        input.update(cx, |t, cx| t.set_text(&value, cx));
        self.regrant_gh(cx);
    }

    fn clear_gh_path(&mut self, cx: &mut Context<Self>) {
        self.apply(PluginChange::exec(GH_PLUGIN, GH_PROGRAM, ""), cx);
        if let Some(ui) = self.gifs.as_mut() {
            ui.path_error = None;
            ui.gh_dirty = false;
        }
        if let Some(input) = self.gifs.as_ref().and_then(|u| u.gh.clone()) {
            input.update(cx, |t, cx| t.set_text("", cx));
        }
        self.regrant_gh(cx);
    }

    /// After the path is written, update the installed plugin's grant so the
    /// next run uses exactly the path shown on screen. Not installed: there is
    /// nothing to re-grant. `now` comes from the app clock, never `SystemTime`.
    fn regrant_gh(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        if !github_state(&self.settings(cx), cx).0 {
            return;
        }
        let plugins = self.settings(cx).plugins;
        let now = components::now(cx).as_millisecond();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = async move {
                manager
                    .regrant_exec(GH_PLUGIN, GH_PROGRAM, &plugins, now)
                    .await
            };
            let result = match handle {
                Some(h) => h.spawn(future).await.unwrap_or_else(|e| Err(e.to_string())),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                if result.is_err() {
                    let l = i18n::gpui::localizer(cx);
                    let ui = v.gifs.get_or_insert_with(GifUi::new);
                    ui.path_error = Some(t!(l, "settings-plugin-path-regrant-failed").into_owned());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn save_gif_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(input) = self.gifs.as_ref().and_then(|u| u.inputs.get(id).cloned()) else {
            return;
        };
        let key = input.read(cx).text().trim().to_owned();
        if key.is_empty() {
            return;
        }
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.error = Some(t!(l, "settings-gif-unavailable").into_owned());
            cx.notify();
            return;
        };
        let id = id.to_owned();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = {
                let manager = manager.clone();
                let id = id.clone();
                async move { manager.set_up(&id, &key).await }
            };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    Err(components::gif_picker::GifError::Failed(e.to_string()))
                }),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                let ui = v.gifs.get_or_insert_with(GifUi::new);
                match result {
                    Ok(()) => {
                        ui.error = None;
                        input.update(cx, |t, cx| t.set_text("", cx));
                    }
                    Err(_) => {
                        let l = i18n::gpui::localizer(cx);
                        ui.error = Some(t!(l, "settings-gif-key-failed").into_owned());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_gif_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.error = Some(t!(l, "settings-gif-unavailable").into_owned());
            cx.notify();
            return;
        };
        let id = id.to_owned();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = {
                let manager = manager.clone();
                let id = id.clone();
                async move { manager.remove_key(&id).await }
            };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    Err(components::gif_picker::GifError::Failed(e.to_string()))
                }),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                let ui = v.gifs.get_or_insert_with(GifUi::new);
                if result.is_err() {
                    let l = i18n::gpui::localizer(cx);
                    ui.error = Some(t!(l, "settings-gif-key-failed").into_owned());
                } else {
                    ui.error = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn install_gif(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if cx.try_global::<PluginManager>().is_none() {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.error = Some(t!(l, "settings-gif-unavailable").into_owned());
            cx.notify();
            return;
        }
        self.ask_install(id.to_owned(), InstallCard::Gif, None, window, cx);
    }

    fn uninstall_gif(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        let plugins = self.settings(cx).plugins;
        let id = id.to_owned();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = {
                let manager = manager.clone();
                let id = id.clone();
                async move { manager.uninstall(&id, &plugins).await }
            };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    Err(components::gif_picker::GifError::Failed(e.to_string()))
                }),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                let ui = v.gifs.get_or_insert_with(GifUi::new);
                if result.is_err() {
                    let l = i18n::gpui::localizer(cx);
                    ui.error = Some(t!(l, "settings-gif-uninstall-failed").into_owned());
                } else {
                    ui.error = None;
                    if let Some(input) = v.gifs.as_ref().and_then(|u| u.inputs.get(&id).cloned()) {
                        input.update(cx, |t, cx| t.set_text("", cx));
                    }
                    plugin_runtime::plugins_changed(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn install_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.try_global::<PluginManager>().is_none() {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.plugin_error = Some(t!(l, "settings-plugin-install-failed").into_owned());
            cx.notify();
            return;
        }
        self.ask_install(GH_PLUGIN.to_owned(), InstallCard::Github, None, window, cx);
    }

    /// Downloads and stages plugin `id`, then shows the install consent
    /// dialog. Nothing is installed until the user presses Install.
    pub(super) fn ask_install(
        &mut self,
        id: String,
        card: InstallCard,
        version: Option<semver::Version>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        if self.plugin_install.is_some() || self.install_busy.is_some() {
            return;
        }
        self.install_busy = Some(InstallBusy::Plugin(id.clone()));
        cx.notify();
        let handle = crate::runtime::handle(cx);
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let future = {
                let manager = manager.clone();
                let id = id.clone();
                async move { manager.prepare_install(&id, version).await }
            };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    crate::log::warn(&format!("plugin install task: {e}"));
                    Err(InstallFailure::Failed)
                }),
                None => future.await,
            };
            cx.update_window(window_handle, |_, window, cx| {
                this.update(cx, |v, cx| {
                    v.install_busy = None;
                    match result {
                        Ok(consent) => v.show_install(id, card, &consent, window, cx),
                        Err(failure) => {
                            v.settle_channel(&id, card, false, cx);
                            v.install_failed(card, Some(&failure), cx);
                            cx.notify();
                        }
                    }
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    fn show_install(
        &mut self,
        id: String,
        card: InstallCard,
        consent: &client_plugin_host::install::ConsentRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let l = i18n::gpui::localizer(cx);
        let info = crate::plugins::consent::install_info(&l, consent);
        let dialog = cx.new(|cx| components::plugin_install::PluginInstallDialog::new(info, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |v: &mut Self,
             _: &Entity<components::plugin_install::PluginInstallDialog>,
             ev: &components::plugin_install::PluginInstallEvent,
             window: &mut Window,
             cx: &mut Context<Self>| {
                let accepted = *ev == components::plugin_install::PluginInstallEvent::Install;
                v.answer_install(accepted, window, cx);
            },
        );
        let focus = dialog.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.plugin_install = Some(InstallPane {
            id,
            card,
            dialog,
            _sub: sub,
        });
        cx.notify();
    }

    /// The install dialog's answer: commit (Install) or drop (Cancel) the
    /// staged package, and close the dialog.
    pub(crate) fn answer_install(
        &mut self,
        accepted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.plugin_install.take() else {
            return;
        };
        if let Some(focus) = self.focus.clone() {
            window.focus(&focus, cx);
        }
        cx.notify();
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        let InstallPane { id, card, .. } = pane;
        if !accepted {
            self.settle_channel(&id, card, false, cx);
        }
        if accepted {
            self.install_busy = Some(if card == InstallCard::File {
                InstallBusy::File
            } else {
                InstallBusy::Plugin(id.clone())
            });
        }
        let handle = crate::runtime::handle(cx);
        let settle_id = id.clone();
        cx.spawn(async move |this, cx| {
            // `Err(None)`: the card's generic message.
            let future = async move {
                if card == InstallCard::File {
                    manager
                        .commit_file_install(accepted)
                        .await
                        .map_err(|_| None)
                } else {
                    manager.commit_install(&id, accepted).await.map_err(Some)
                }
            };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or(Err(None)),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                v.install_busy = None;
                if accepted {
                    v.settle_channel(&settle_id, card, result.is_ok(), cx);
                }
                if accepted && result.is_ok() {
                    plugin_runtime::plugins_changed(cx);
                }
                if let (true, Err(failure)) = (accepted, &result) {
                    v.install_failed(card, failure.as_ref(), cx);
                } else {
                    let ui = v.gifs.get_or_insert_with(GifUi::new);
                    match card {
                        InstallCard::Gif => ui.error = None,
                        InstallCard::Github => ui.plugin_error = None,
                        InstallCard::File => ui.file_error = None,
                        InstallCard::Browser => {
                            if let Some(b) = v.plugin_browser.as_mut() {
                                b.error = None;
                            }
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows why an install failed on the card it started from: the
    /// specific reason when there is one, else the card's generic message.
    fn install_failed(
        &mut self,
        card: InstallCard,
        failure: Option<&InstallFailure>,
        cx: &mut Context<Self>,
    ) {
        let l = i18n::gpui::localizer(cx);
        let specific = failure.and_then(|f| install_failure_text(&l, card, f));
        let generic = match card {
            InstallCard::Gif => t!(l, "settings-gif-install-failed"),
            InstallCard::Github => t!(l, "settings-plugin-install-failed"),
            InstallCard::File => t!(l, "settings-plugins-file-failed"),
            InstallCard::Browser => t!(l, "plugin-browser-install-failed"),
        };
        let text = specific.unwrap_or_else(|| generic.into_owned());
        self.set_card_error(card, text);
    }

    /// Shows `text` as the error of the card `card`.
    pub(super) fn set_card_error(&mut self, card: InstallCard, text: String) {
        let ui = self.gifs.get_or_insert_with(GifUi::new);
        match card {
            InstallCard::Gif => ui.error = Some(text),
            InstallCard::Github => ui.plugin_error = Some(text),
            InstallCard::File => ui.file_error = Some(text),
            InstallCard::Browser => {
                if let Some(b) = self.plugin_browser.as_mut() {
                    b.error = Some(text);
                }
            }
        }
    }

    /// The open install dialog, for a test.
    pub fn install_dialog(
        &self,
    ) -> Option<&Entity<components::plugin_install::PluginInstallDialog>> {
        self.plugin_install.as_ref().map(|p| &p.dialog)
    }

    fn uninstall_github(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            let l = i18n::gpui::localizer(cx);
            let ui = self.gifs.get_or_insert_with(GifUi::new);
            ui.plugin_error = Some(t!(l, "settings-plugin-uninstall-failed").into_owned());
            cx.notify();
            return;
        };
        let plugins = self.settings(cx).plugins.clone();
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = async move { manager.uninstall(GH_PLUGIN, &plugins).await };
            let result = match handle {
                Some(handle) => handle.spawn(future).await.unwrap_or_else(|e| {
                    Err(components::gif_picker::GifError::Failed(e.to_string()))
                }),
                None => future.await,
            };
            this.update(cx, |v, cx| {
                let ui = v.gifs.get_or_insert_with(GifUi::new);
                if result.is_err() {
                    let l = i18n::gpui::localizer(cx);
                    ui.plugin_error = Some(t!(l, "settings-plugin-uninstall-failed").into_owned());
                } else {
                    ui.plugin_error = None;
                    plugin_runtime::plugins_changed(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Loads the installed plugins and reads every catalog provider's key
    /// names once, then repaints. The flag stays set: a Save, Remove, Install
    /// or Uninstall updates the manager's cache itself and notifies, so
    /// priming again on every render would only loop.
    pub(super) fn prime_gif_keys(&mut self, cx: &mut Context<Self>) {
        if self.gifs_primed {
            return;
        }
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        self.gifs_primed = true;
        let plugins = self.settings(cx).plugins;
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = async move {
                // An install from a previous session lives in the plugins
                // folder; open it so the page offers Uninstall, not Install.
                // Launch refreshes the plugin index when an official plugin
                // is installed, and an install fetches it first: no second
                // fetch here.
                manager.refresh(&plugins).await;
                manager.prime_keys().await;
            };
            match handle {
                Some(handle) => {
                    let _ = handle.spawn(future).await;
                }
                None => future.await,
            }
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_name_their_settings_keys() {
        let e = GifChange::Enabled("giphy".into(), true);
        assert_eq!(e.key_path(), vec!["plugins", "giphy", "enabled"]);
        assert_eq!(e.raw_json(), "true");
        let r = GifChange::Rating("pg-13");
        assert_eq!(r.key_path(), vec!["gifs", "rating"]);
        assert_eq!(r.raw_json(), "\"pg-13\"");
        let s = GifChange::SendAs(GifSendAs::Upload);
        assert_eq!(s.key_path(), vec!["gifs", "send_as"]);
        assert_eq!(s.raw_json(), "\"upload\"");
        let f = GifChange::Folder(Some("/gifs".into()));
        assert_eq!(f.key_path(), vec!["gifs", "folder"]);
        assert_eq!(f.raw_json(), "\"/gifs\"");
        assert_eq!(GifChange::Folder(None).raw_json(), "null");
        let p = GifChange::Providers(vec!["my-gifs".into(), "giphy".into()]);
        assert_eq!(p.key_path(), vec!["gifs", "providers"]);
        assert_eq!(p.raw_json(), "[\"my-gifs\",\"giphy\"]");
    }
}
