//! The Settings window (spec 7.1, the SettingsGeneral board): a left
//! navigation of pages and the page itself. Pages not built yet say so and
//! offer `settings.json`. Every control writes its key through
//! [`settings::edit_file`], so the file watcher applies it like a hand edit;
//! the page reads the live [`SettingsStore`] at render time, so it also
//! follows edits made in the file. Nothing here polls or arms a timer.

// The texts of this window are messages of the app's own catalog, `parla`:
// this `t!` looks them up there (as the `plugin_runtime` crate does). The ids live in
// `apps/desktop/i18n`.
macro_rules! t {
    ($cx:expr, $id:literal $(, $k:ident = $v:expr)* $(,)?) => {{
        match i18n::__private::args([
            $((stringify!($k), i18n::__private::ArgValue::into_value($v)),)*
        ]) {
            args => {
                use i18n::Translate as _;
                ($cx).localizer().format("parla", $id, Some(&args))
            }
        }
    }};
}

// The app's leaf modules, under the paths this window's code has always used.
pub(crate) use ::plugin_runtime as plugins;
pub(crate) use app_core::{
    actions, ai_backend, log, process_stats, runtime, secret_store, shortcuts, titlebar,
    window_options,
};

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use components::a11y::Named as _;
use components::controls::{ButtonKind, button_frame, compact, on_activate_app};
use components::icon::{Icon, IconName};
use components::keycap::Glyphs;
use components::settings_controls::{
    ThemePreview, add_keyword, choice_card_with_art, density_card, import_theme_card, keyword_chip,
    keyword_field, nav_item, notice, parse_time, radio_card, searchable_select, segment,
    segment_icon, segment_keys, segmented, segmented_group, select, select_option, select_trigger,
    settings_danger_section, settings_row, settings_row_keys, settings_section, slider, stepper,
    stepper_button, switch, theme_card, time_field,
};
use components::text_input::{TextInput, TextInputEvent};

use app_core::app_confirm::{self, ConfirmPane};
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable as _, Global,
    IntoElement, KeyDownEvent, Render, SharedString, Subscription, Window, WindowHandle, div,
    prelude::*, size,
};
use plugins::previews::LinkPreviews;
use settings::{
    AccentPreset, AppIconStyle, Clock, Density, DesktopNotifications, DockIcon, InlineImages,
    LocaleSetting, QuietHours, ReduceMotion, SendKey, Settings, SettingsStore, SidebarSort,
    ThemeMode, UI_FONT_SIZE_RANGE, UpdateChannel, Weekday,
};
use themes::{ActiveTheme as _, Appearance, ThemeKind, ThemeRegistry, metrics};

mod host;
pub use host::{
    AccountRow, AccountStatus, DeviceLister, IndexState, OnChange, OnSignal, SettingsHost,
    SettingsHostHandle, StoreStatus, WorkspaceIndex, WorkspaceSignal, host, install,
};

mod accounts_page;
mod advanced_page;
mod ai_page;
mod calls_page;
pub mod device_check;
mod device_tests;
mod gif_page;
mod keymap_page;
mod live_readout;
mod mcp_page;
mod notify_overrides;
mod sound_picker;
pub use sound_picker::effective as effective_sound;
mod plugin_browser;
mod plugin_versions;
pub mod theme_editor;
mod theme_editor_page;

pub use accounts_page::{CACHE_MB_STEPS, PrivacyChange, RETENTION_STEPS, StorageChange};
pub use advanced_page::{AdvancedChange, IMAGE_CACHE_STEPS, LEAN_STEPS, MESSAGE_WINDOW_STEPS};
pub use ai_page::{AiChange, AiStatus};
pub use calls_page::{CallsChange, RINGTONE_CHIME, RINGTONE_NONE};
pub use device_tests::{TestState, video_picture};
pub use gif_page::{
    GifChange, GithubExecState, InstallCard, PinnedCatalogPackaged, PinnedPackagedVersion,
    PinnedPluginBlocks, PinnedPluginStops, PinnedPluginVersions, PluginChange, github_exec_lines,
    github_exec_write_lines, github_pattern_lines, install_failure_text, move_provider,
    path_problem_text,
};
pub use keymap_page::context_label;
pub use live_readout::{
    PinnedReadout, READOUT_INTERVAL, Reading, Readings, ReadoutRow, ReadoutSampler,
    readings_between, readout_rows,
};
pub use mcp_page::{McpChange, McpWorkspaceField, mcp_client_config};
pub use notify_overrides::{NoOverrides, OverrideRow, OverridesSource};

/// A page of the Settings window, in the order of the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Appearance,
    Notifications,
    Keymap,
    Workspaces,
    Privacy,
    Calls,
    Ai,
    Plugins,
    Mcp,
    Advanced,
}

impl Page {
    pub const ALL: [Page; 11] = [
        Page::General,
        Page::Appearance,
        Page::Notifications,
        Page::Keymap,
        Page::Workspaces,
        Page::Privacy,
        Page::Calls,
        Page::Ai,
        Page::Plugins,
        Page::Mcp,
        Page::Advanced,
    ];

    /// Stable id: the control ids and the catalog keys use it.
    pub fn id(self) -> &'static str {
        match self {
            Page::General => "general",
            Page::Appearance => "appearance",
            Page::Notifications => "notifications",
            Page::Keymap => "keymap",
            Page::Workspaces => "workspaces",
            Page::Privacy => "privacy",
            Page::Calls => "calls",
            Page::Ai => "ai",
            Page::Plugins => "plugins",
            Page::Mcp => "mcp",
            Page::Advanced => "advanced",
        }
    }

    /// The page's name, as the navigation shows it.
    pub fn label(self, l: &i18n::Localizer) -> String {
        let key = match self {
            Page::General => "settings-page-general",
            Page::Appearance => "settings-page-appearance",
            Page::Notifications => "settings-page-notifications",
            Page::Keymap => "settings-page-keymap",
            Page::Workspaces => "settings-page-workspaces",
            Page::Privacy => "settings-page-privacy",
            Page::Calls => "settings-page-calls",
            Page::Ai => "settings-page-ai",
            Page::Plugins => "settings-page-plugins",
            Page::Mcp => "settings-page-mcp",
            Page::Advanced => "settings-page-advanced",
        };
        l.format("parla", key, None).into_owned()
    }

    /// The catalog keys of the page's section headings, in the order it draws
    /// them. The quick switcher lists them; `tests/headings.rs` keeps the list
    /// in step with the pages.
    pub fn sections(self) -> &'static [&'static str] {
        match self {
            Page::General => &[
                "settings-language-title",
                "settings-startup-title",
                "settings-dock-title",
                "settings-tray-title",
                "settings-links-title",
                "settings-messages-title",
                "settings-updates-title",
            ],
            Page::Appearance => &[
                "settings-theme-title",
                "settings-accent-title",
                "settings-app-icon-title",
                "settings-density-title",
                "settings-typography-title",
                "settings-sidebar-title",
                "settings-composer-title",
                "settings-motion-title",
            ],
            Page::Notifications => &[
                "settings-desktop-title",
                "settings-keywords-title",
                "settings-sound-title",
                "settings-quiet-title",
                "settings-overrides-title",
                "settings-live-calls-title",
            ],
            Page::Keymap => &[],
            Page::Workspaces => &["settings-accounts-list-title"],
            Page::Privacy => &[
                "settings-store-title",
                "settings-accounts-credentials-title",
                "settings-accounts-export-title",
                "settings-danger-title",
            ],
            Page::Calls => &[
                "settings-calls-ringing-title",
                "settings-calls-join-title",
                "settings-calls-devices-title",
            ],
            Page::Ai => &[
                "settings-ai-switch-title",
                "settings-ai-workspaces-title",
                "settings-ai-providers-title",
                "settings-ai-connection-title",
                "settings-ai-semantic-title",
                "settings-ai-privacy-title",
            ],
            Page::Plugins => &[
                "settings-plugins-local-heading",
                "settings-plugin-renderer-heading",
                "settings-gif-providers-title",
            ],
            Page::Mcp => &[
                "settings-mcp-shared-title",
                "settings-mcp-workspaces-title",
                "settings-mcp-tools-title",
                "settings-mcp-audit-title",
                "settings-mcp-server-title",
                "settings-mcp-cli-title",
            ],
            Page::Advanced => &[
                "settings-memory-title",
                "settings-readout-title",
                "settings-logs-title",
                "settings-danger-title",
            ],
        }
    }

    /// A heading of [`Page::sections`] as the page shows it.
    pub fn section_label(key: &str, l: &i18n::Localizer) -> String {
        if key == "settings-mcp-tools-title" {
            let count = mcp_page::tool_count();
            return t!(l, "settings-mcp-tools-title", count = count).into_owned();
        }
        l.format("parla", key, None).into_owned()
    }

    /// Whether this computer draws the heading: the dock and tray sections
    /// depend on the platform.
    pub fn section_available(key: &str) -> bool {
        match key {
            "settings-dock-title" => DesktopIcon::current() == DesktopIcon::Dock,
            "settings-tray-title" => DesktopIcon::current() == DesktopIcon::Tray,
            _ => true,
        }
    }

    /// The board's icon for the page, drawn in the navigation.
    pub fn icon(self) -> IconName {
        match self {
            Page::General => IconName::Sliders,
            Page::Appearance => IconName::Palette,
            Page::Notifications => IconName::Bell,
            Page::Keymap => IconName::Keyboard,
            Page::Workspaces => IconName::Layers,
            Page::Privacy => IconName::Shield,
            Page::Calls => IconName::Phone,
            Page::Ai => IconName::Zap,
            Page::Plugins => IconName::Plug,
            Page::Mcp => IconName::Server,
            Page::Advanced => IconName::Command,
        }
    }
}

/// One edit a General page control makes: the settings key and its value.
#[derive(Clone, Debug, PartialEq)]
pub enum GeneralChange {
    Locale(LocaleSetting),
    LaunchAtLogin(bool),
    DockIcon(DockIcon),
    RestoreWindows(bool),
    Clock(Clock),
    InlineImages(InlineImages),
    UpdatesCheck(bool),
    UpdatesChannel(UpdateChannel),
    /// The tray icon (the Linux General page's switch).
    Tray(bool),
    /// "Open conversation links in Parla".
    OpenLinks(bool),
}

/// What the General page offers for the app's icon outside the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopIcon {
    /// macOS: where the icon shows, Dock and menu bar.
    Dock,
    /// Linux: no Dock, so a switch for the tray icon.
    Tray,
    /// No section (Windows for now).
    Hidden,
}

impl DesktopIcon {
    /// The section of the platform this build is for.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Dock
        } else if cfg!(target_os = "linux") {
            Self::Tray
        } else {
            Self::Hidden
        }
    }
}

impl GeneralChange {
    /// The key in `settings.json`, from the top-level object.
    pub fn key_path(&self) -> &'static [&'static str] {
        match self {
            Self::Locale(_) => &["locale"],
            Self::LaunchAtLogin(_) => &["launch_at_login"],
            Self::DockIcon(_) => &["dock_icon"],
            Self::RestoreWindows(_) => &["windows", "restore"],
            Self::Clock(_) => &["messages", "clock"],
            Self::InlineImages(_) => &["messages", "inline_images"],
            Self::UpdatesCheck(_) => &["updates", "check"],
            Self::UpdatesChannel(_) => &["updates", "channel"],
            Self::Tray(_) => &["tray"],
            Self::OpenLinks(_) => &["links", "open_in_parla"],
        }
    }

    /// The new value as JSON text, spelled as the model reads it.
    pub fn raw_json(&self) -> String {
        let json = match self {
            Self::Locale(v) => serde_json::to_string(v),
            Self::LaunchAtLogin(v)
            | Self::UpdatesCheck(v)
            | Self::RestoreWindows(v)
            | Self::Tray(v)
            | Self::OpenLinks(v) => serde_json::to_string(v),
            Self::DockIcon(v) => serde_json::to_string(v),
            Self::Clock(v) => serde_json::to_string(v),
            Self::InlineImages(v) => serde_json::to_string(v),
            Self::UpdatesChannel(v) => serde_json::to_string(v),
        };
        json.unwrap_or_default()
    }

    /// Writes the key into the file in place (comments stay). `Ok(false)`:
    /// the file is not a JSON object, nothing was written.
    pub fn write(&self, file: &Path) -> io::Result<bool> {
        settings::edit_file(file, self.key_path(), &self.raw_json())
    }
}

/// What the General page shows: the live values of its keys.
#[derive(Clone, Debug, PartialEq)]
pub struct GeneralModel {
    pub locale: LocaleSetting,
    pub launch_at_login: bool,
    pub dock_icon: DockIcon,
    pub restore_windows: bool,
    pub clock: Clock,
    pub inline_images: InlineImages,
    pub updates_check: bool,
    pub updates_channel: UpdateChannel,
    pub tray: bool,
    pub open_links: bool,
}

impl GeneralModel {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            locale: s.locale.clone(),
            launch_at_login: s.launch_at_login,
            dock_icon: s.dock_icon,
            restore_windows: s.windows.restore,
            clock: s.messages.clock,
            inline_images: s.messages.inline_images,
            updates_check: s.updates.check,
            updates_channel: s.updates.channel,
            tray: s.tray,
            open_links: s.links.open_in_parla,
        }
    }

    /// Reads the settings store (defaults when the app has none).
    pub fn read(cx: &App) -> Self {
        match cx.try_global::<SettingsStore>() {
            Some(store) => Self::from_settings(store.current()),
            None => Self::from_settings(&Settings::default()),
        }
    }
}

/// One edit a page control makes: a settings key and its new value.
pub trait SettingChange {
    /// The key in `settings.json`, from the top-level object. A workspace's
    /// MCP policy key carries the workspace key, so the path is owned.
    fn path(&self) -> Vec<String>;
    /// The new value as JSON text, spelled as the model reads it.
    fn raw_json(&self) -> String;
    /// Writes the key into the file in place (comments stay). `Ok(false)`:
    /// the file is not a JSON object, nothing was written.
    fn write(&self, file: &Path) -> io::Result<bool> {
        let path = self.path();
        let refs: Vec<&str> = path.iter().map(String::as_str).collect();
        settings::edit_file(file, &refs, &self.raw_json())
    }
}

fn owned(path: &[&str]) -> Vec<String> {
    path.iter().map(|s| (*s).to_string()).collect()
}

impl SettingChange for GeneralChange {
    fn path(&self) -> Vec<String> {
        owned(GeneralChange::key_path(self))
    }
    fn raw_json(&self) -> String {
        GeneralChange::raw_json(self)
    }
}

fn json_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// One edit an Appearance page control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum AppearanceChange {
    ThemeMode(ThemeMode),
    ThemeLight(String),
    ThemeDark(String),
    Density(Density),
    ReduceMotion(ReduceMotion),
    Accent(AccentPreset),
    AppIcon(AppIconStyle),
    SendKey(SendKey),
    SidebarUnreads(bool),
    SidebarSort(SidebarSort),
    ShowAvatars(bool),
    UiFontFamily(String),
    UiFontSize(f32),
    BufferFontFamily(String),
}

impl AppearanceChange {
    pub fn key_path(&self) -> &'static [&'static str] {
        match self {
            Self::ThemeMode(_) => &["theme", "mode"],
            Self::ThemeLight(_) => &["theme", "light"],
            Self::ThemeDark(_) => &["theme", "dark"],
            Self::Density(_) => &["density"],
            Self::ReduceMotion(_) => &["reduce_motion"],
            Self::Accent(_) => &["accent_preset"],
            Self::AppIcon(_) => &["app_icon"],
            Self::SendKey(_) => &["send_key"],
            Self::SidebarUnreads(_) => &["sidebar", "show_unreads_section"],
            Self::SidebarSort(_) => &["sidebar", "sort"],
            Self::ShowAvatars(_) => &["messages", "show_avatars"],
            Self::UiFontFamily(_) => &["ui_font_family"],
            Self::UiFontSize(_) => &["ui_font_size"],
            Self::BufferFontFamily(_) => &["buffer_font_family"],
        }
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::ThemeMode(v) => json_text(v),
            Self::ThemeLight(v) | Self::ThemeDark(v) => json_text(v),
            Self::Density(v) => json_text(v),
            Self::ReduceMotion(v) => json_text(v),
            Self::Accent(v) => json_text(v),
            Self::AppIcon(v) => json_text(v),
            Self::SendKey(v) => json_text(v),
            Self::SidebarUnreads(v) => json_text(v),
            Self::SidebarSort(v) => json_text(v),
            Self::ShowAvatars(v) => json_text(v),
            Self::UiFontFamily(v) => json_text(v),
            Self::UiFontSize(v) => json_text(v),
            Self::BufferFontFamily(v) => json_text(v),
        }
    }

    pub fn write(&self, file: &Path) -> io::Result<bool> {
        settings::edit_file(file, self.key_path(), &self.raw_json())
    }
}

impl SettingChange for AppearanceChange {
    fn path(&self) -> Vec<String> {
        owned(AppearanceChange::key_path(self))
    }
    fn raw_json(&self) -> String {
        AppearanceChange::raw_json(self)
    }
}

/// What the Appearance page shows: the live values of its keys.
#[derive(Clone, Debug, PartialEq)]
pub struct AppearanceModel {
    pub mode: ThemeMode,
    pub light: String,
    pub dark: String,
    pub density: Density,
    pub reduce_motion: ReduceMotion,
    pub accent: AccentPreset,
    pub app_icon: AppIconStyle,
    pub send_key: SendKey,
    pub show_unreads: bool,
    pub sort: SidebarSort,
    pub show_avatars: bool,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    pub buffer_font_family: String,
}

impl AppearanceModel {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            mode: s.theme.mode,
            light: s.theme.light.clone(),
            dark: s.theme.dark.clone(),
            density: s.density,
            reduce_motion: s.reduce_motion,
            accent: s.accent_preset,
            app_icon: s.app_icon,
            send_key: s.send_key,
            show_unreads: s.sidebar.show_unreads_section,
            sort: s.sidebar.sort,
            show_avatars: s.messages.show_avatars,
            ui_font_family: s.ui_font_family.clone(),
            ui_font_size: s.ui_font_size,
            buffer_font_family: s.buffer_font_family.clone(),
        }
    }

    pub fn read(cx: &App) -> Self {
        Self::from_settings(&current_settings(cx))
    }
}

/// One edit a Notifications page control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum NotificationsChange {
    Desktop(DesktopNotifications),
    Keywords(Vec<String>),
    Sound(String),
    MentionSound(String),
    /// `None` turns quiet hours off (`null` in the file).
    QuietHours(Option<QuietHours>),
    ShowPreview(bool),
    LiveCallRing(bool),
}

impl NotificationsChange {
    pub fn key_path(&self) -> &'static [&'static str] {
        match self {
            Self::Desktop(_) => &["notifications", "desktop"],
            Self::Keywords(_) => &["notifications", "keywords"],
            Self::Sound(_) => &["notifications", "sound"],
            Self::MentionSound(_) => &["notifications", "mention_sound"],
            Self::QuietHours(_) => &["notifications", "quiet_hours"],
            Self::ShowPreview(_) => &["notifications", "show_preview"],
            Self::LiveCallRing(_) => &["calls", "ring"],
        }
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::Desktop(v) => json_text(v),
            Self::Keywords(v) => json_text(v),
            Self::Sound(v) | Self::MentionSound(v) => json_text(v),
            Self::QuietHours(v) => json_text(v),
            Self::ShowPreview(v) => json_text(v),
            Self::LiveCallRing(v) => json_text(v),
        }
    }

    pub fn write(&self, file: &Path) -> io::Result<bool> {
        settings::edit_file(file, self.key_path(), &self.raw_json())
    }
}

impl SettingChange for NotificationsChange {
    fn path(&self) -> Vec<String> {
        owned(NotificationsChange::key_path(self))
    }
    fn raw_json(&self) -> String {
        NotificationsChange::raw_json(self)
    }
}

/// The weekday tiles of quiet hours: day, element id, letter key and full-name key.
const QUIET_DAYS: [(Weekday, &str, &str, &str); 7] = [
    (
        Weekday::Mon,
        "settings-quiet-day-mon",
        "settings-quiet-mon",
        "settings-quiet-mon-name",
    ),
    (
        Weekday::Tue,
        "settings-quiet-day-tue",
        "settings-quiet-tue",
        "settings-quiet-tue-name",
    ),
    (
        Weekday::Wed,
        "settings-quiet-day-wed",
        "settings-quiet-wed",
        "settings-quiet-wed-name",
    ),
    (
        Weekday::Thu,
        "settings-quiet-day-thu",
        "settings-quiet-thu",
        "settings-quiet-thu-name",
    ),
    (
        Weekday::Fri,
        "settings-quiet-day-fri",
        "settings-quiet-fri",
        "settings-quiet-fri-name",
    ),
    (
        Weekday::Sat,
        "settings-quiet-day-sat",
        "settings-quiet-sat",
        "settings-quiet-sat-name",
    ),
    (
        Weekday::Sun,
        "settings-quiet-day-sun",
        "settings-quiet-sun",
        "settings-quiet-sun-name",
    ),
];
/// Quiet hours a switch turns on.
const QUIET_FROM: &str = "20:00";
const QUIET_TO: &str = "08:00";

/// What the Notifications page shows: the live values of its keys.
#[derive(Clone, Debug, PartialEq)]
pub struct NotificationsModel {
    pub desktop: DesktopNotifications,
    pub keywords: Vec<String>,
    pub sound_on: bool,
    pub quiet_hours: Option<QuietHours>,
    pub show_preview: bool,
    pub live_call_ring: bool,
}

impl NotificationsModel {
    pub fn from_settings(s: &Settings) -> Self {
        Self {
            desktop: s.notifications.desktop,
            keywords: s.notifications.keywords.clone(),
            sound_on: s.notifications.sound != sounds::NONE,
            quiet_hours: s.notifications.quiet_hours.clone(),
            show_preview: s.notifications.show_preview,
            live_call_ring: s.calls.ring,
        }
    }

    pub fn read(cx: &App) -> Self {
        Self::from_settings(&current_settings(cx))
    }
}

/// Quiet-hours days after a click on `day`. An empty list means every day, so
/// the first click leaves the six others; picking all seven goes back to the
/// empty list; the last day cannot be taken off (that would silence nothing).
pub fn toggle_day(days: &[Weekday], day: Weekday) -> Vec<Weekday> {
    let mut set: Vec<Weekday> = if days.is_empty() {
        Weekday::ALL.to_vec()
    } else {
        days.to_vec()
    };
    if let Some(i) = set.iter().position(|d| *d == day) {
        if set.len() > 1 {
            set.remove(i);
        }
    } else {
        set.push(day);
        set.sort();
    }
    if set.len() == Weekday::ALL.len() {
        set.clear();
    }
    set
}

/// The live settings (defaults when the app has no store).
fn current_settings(cx: &App) -> Settings {
    match cx.try_global::<SettingsStore>() {
        Some(store) => store.current().clone(),
        None => Settings::default(),
    }
}

/// `base` with each `(key path, JSON value)` edit applied on top, for a value
/// written to the file but not yet reloaded. A value that does not read back
/// is ignored.
pub fn overlay(base: &Settings, edits: &[(&[&str], &str)]) -> Settings {
    let Ok(mut doc) = serde_json::to_value(base) else {
        return base.clone();
    };
    for (path, raw) in edits {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
            continue;
        };
        set_path(&mut doc, path, value);
    }
    serde_json::from_value(doc).unwrap_or_else(|_| base.clone())
}

fn set_path(doc: &mut serde_json::Value, path: &[&str], value: serde_json::Value) {
    match path {
        [] => {}
        [last] => {
            if let Some(obj) = doc.as_object_mut() {
                obj.insert((*last).to_string(), value);
            }
        }
        [first, rest @ ..] => {
            // A missing object on the way is made, as the file edit does (a
            // workspace's first MCP policy key).
            if let Some(obj) = doc.as_object_mut() {
                let next = obj
                    .entry((*first).to_string())
                    .or_insert_with(|| serde_json::Value::Object(Default::default()));
                set_path(next, rest, value);
            }
        }
    }
}

/// A value written to the file that the settings store has not reloaded yet.
/// It stays valid for the store generation it was written in, so a second
/// click before the reload reads what the first one wrote.
struct Pending {
    path: Vec<String>,
    raw: String,
    generation: u64,
}

/// The text inputs of the Notifications page, made on first use.
struct Inputs {
    keyword: Entity<TextInput>,
    from: Entity<TextInput>,
    to: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

/// Audit entries the MCP page lists.
const RECENT_AUDIT_ROWS: usize = 5;

pub struct SettingsView {
    path: PathBuf,
    version: SharedString,
    page: Page,
    language_open: bool,
    /// The Settings header's search field, made on first use.
    search: Option<Entity<TextInput>>,
    _search_subs: Vec<Subscription>,
    /// The installed font families for the Appearance page, read once.
    fonts: Option<Rc<Vec<SharedString>>>,
    /// The Appearance page's Interface or Code font select is open.
    ui_font_open: bool,
    code_font_open: bool,
    /// The Calls page's microphone or speaker select is open.
    pub(crate) device_open: Option<calls_page::DeviceSide>,
    /// The Notifications page's live_call ringtone select is open.
    ringtone_open: bool,
    /// Stops the ringtone a preview button is playing.
    ringtone_stop: Option<Box<dyn FnOnce()>>,
    /// The Plugins page's open version select: the plugin's id.
    plugin_version_open: Option<String>,
    /// Plugin whose channel switch found no version to switch to.
    plugin_version_note: Option<String>,
    /// Plugin and channel to restore when its channel-switch install does
    /// not go ahead.
    channel_revert: Option<(String, settings::PluginChannel)>,
    /// The overrides table's open pill menu, if any.
    override_menu: Option<notify_overrides::OverrideMenu>,
    /// Where the overrides table reads and writes; `None`: the running
    /// sessions.
    overrides: Option<Rc<dyn OverridesSource>>,
    /// The devices listed when a device select last opened.
    pub(crate) device_names: (Vec<String>, Vec<String>),
    /// The cameras listed when the camera select last opened.
    pub(crate) camera_names: Vec<String>,
    /// The Calls page's camera preview and microphone test, made on first
    /// show; they run only after a press.
    pub(crate) camera_preview: Option<Entity<device_tests::CameraPreview>>,
    pub(crate) mic_meter: Option<Entity<device_tests::MicMeter>>,
    focus: Option<FocusHandle>,
    focused: bool,
    /// An assistive technology listens (`Window::is_a11y_active`), read once
    /// a render: only then do the controls carry their roles and names.
    pub(crate) a11y: bool,
    /// The MCP page's newest audit entries, read when the page opens.
    pub(crate) mcp_recent: Option<Vec<store::AuditRow>>,
    pub(crate) _mcp_recent_task: Option<gpui::Task<()>>,
    /// The command installer shown on the MCP page. Tests and visual fixtures
    /// supply one in a temporary or synthetic directory.
    cli_installer: Option<mcp::cli_install::Installer>,
    /// The agent skill installer of the same card; tests supply one in a
    /// temporary directory.
    skill_installer: Option<mcp::skill::SkillInstaller>,
    /// Found agents whose box is unticked.
    pub(crate) skill_unticked: Vec<mcp::skill::Agent>,
    pending: Vec<Pending>,
    /// Why the last edit did not reach the file, shown above the page.
    error: Option<String>,
    inputs: Option<Inputs>,
    /// The Plugins page's API key fields, made on first use.
    gifs: Option<gif_page::GifUi>,
    /// The Plugins page asked the secret store for the key names.
    gifs_primed: bool,
    /// The Keymap page's search, recording and filter, made on first use.
    keymap: Option<keymap_page::KeymapUi>,
    /// The Workspaces page's status pills: the manager's events (accounts
    /// and sessions added or removed, a failed start) and each session's
    /// sign-in state. Conversation-list and message changes are not watched.
    workspaces_watch: Option<Box<dyn std::any::Any>>,
    /// The idle lock: the page is covered while it is on.
    lock_sub: Option<Subscription>,
    /// The callbacks the host runs, built once (the view is notified inside).
    lock_on: Option<OnChange>,
    workspaces_on: Option<OnSignal>,
    lock_focus: Option<FocusHandle>,
    /// The open confirmation for a destructive action, if any.
    app_confirm: Option<ConfirmPane<Self>>,
    /// The open plugin install consent dialog, if any.
    plugin_install: Option<gif_page::InstallPane>,
    /// The install in flight (fetching, staging or committing), if any: its
    /// button spins and every install button waits.
    install_busy: Option<gif_page::InstallBusy>,
    /// The theme editor, open over the Appearance page.
    theme_editor: Option<theme_editor_page::EditorUi>,
    /// The plugin browser, open over the Plugins page.
    plugin_browser: Option<plugin_browser::BrowserUi>,
    /// The General page's section for the icon outside the window.
    desktop_icon: DesktopIcon,
    /// What the Links switch can do, pinned by the tests; `None` asks the
    /// installed link handler.
    link_handler: Option<app_core::link_handler::LinkHandlerStatus>,
    /// The AI page's endpoint field, model list and connection state, made
    /// on first show.
    ai: Option<ai_page::AiUi>,
    /// The Advanced page's "Right now" readout; its timer exists only while
    /// the page is on screen.
    readout: live_readout::LiveReadout,
}

/// Whether the card of theme `name` is marked: in System mode both
/// configured themes are, otherwise the one of the pinned appearance.
pub fn theme_card_selected(mode: ThemeMode, light: &str, dark: &str, name: &str) -> bool {
    match mode {
        ThemeMode::System => name == light || name == dark,
        ThemeMode::Light => name == light,
        ThemeMode::Dark => name == dark,
    }
}

/// The view, for the window and for tests: `path` is the `settings.json`
/// the controls edit.
pub fn view(path: PathBuf, version: String) -> SettingsView {
    SettingsView::new(path, version)
}

/// [`view`] opened on `page`.
/// The plugins folder beside `settings_file`, made when missing.
pub fn plugins_folder(settings_file: &std::path::Path) -> std::io::Result<PathBuf> {
    let root = settings_file
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let dir = settings::ConfigPaths::at(root).plugins_dir;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn view_on(path: PathBuf, version: String, page: Page) -> SettingsView {
    let mut v = SettingsView::new(path, version);
    v.page = page;
    v
}

impl SettingsView {
    /// Shows `rows` as the MCP page's newest audit entries instead of reading
    /// them (the visual tests).
    pub fn with_recent_audit(mut self, rows: Vec<store::AuditRow>) -> Self {
        self.mcp_recent = Some(rows);
        self
    }

    /// Uses `installer` for the Command line card instead of the current app
    /// and the user's real command directory.
    pub fn with_cli_installer(mut self, installer: mcp::cli_install::Installer) -> Self {
        self.cli_installer = Some(installer);
        self
    }

    /// Uses `installer` for the agent skill instead of the agents' folders
    /// of the current user.
    pub fn with_skill_installer(mut self, installer: mcp::skill::SkillInstaller) -> Self {
        self.skill_installer = Some(installer);
        self
    }

    /// Shows another platform's icon section (the tests render Linux's on
    /// any machine).
    pub fn with_desktop_icon(mut self, desktop_icon: DesktopIcon) -> Self {
        self.desktop_icon = desktop_icon;
        self
    }

    /// Shows the Links switch as `status` says (the tests render another
    /// platform's on any machine).
    pub fn with_link_handler(mut self, status: app_core::link_handler::LinkHandlerStatus) -> Self {
        self.link_handler = Some(status);
        self
    }
}

impl SettingsView {
    fn new(path: PathBuf, version: String) -> Self {
        Self {
            path,
            version: version.into(),
            page: Page::General,
            language_open: false,
            search: None,
            _search_subs: Vec::new(),
            fonts: None,
            ui_font_open: false,
            code_font_open: false,
            device_open: None,
            ringtone_open: false,
            ringtone_stop: None,
            plugin_version_open: None,
            plugin_version_note: None,
            channel_revert: None,
            override_menu: None,
            overrides: None,
            device_names: (Vec::new(), Vec::new()),
            camera_names: Vec::new(),
            camera_preview: None,
            mic_meter: None,
            focus: None,
            focused: false,
            a11y: false,
            mcp_recent: None,
            _mcp_recent_task: None,
            cli_installer: None,
            skill_installer: None,
            skill_unticked: Vec::new(),
            pending: Vec::new(),
            error: None,
            inputs: None,
            gifs: None,
            gifs_primed: false,
            keymap: None,
            workspaces_watch: None,
            lock_sub: None,
            lock_on: None,
            workspaces_on: None,
            lock_focus: None,
            app_confirm: None,
            plugin_install: None,
            install_busy: None,
            theme_editor: None,
            plugin_browser: None,
            desktop_icon: DesktopIcon::current(),
            link_handler: None,
            ai: None,
            readout: Default::default(),
        }
    }

    pub fn page(&self) -> Page {
        self.page
    }

    /// The error notice shown above the page, if the last edit failed.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The error of the last rejected reload of the settings file, if any.
    fn store_error(cx: &App) -> Option<String> {
        cx.try_global::<SettingsStore>()
            .and_then(SettingsStore::last_error)
            .map(ToString::to_string)
    }

    /// The text of the notice above the page: the failed edit, else the
    /// reason the settings file was rejected.
    pub fn notice_text(&self, cx: &App) -> Option<String> {
        self.error.clone().or_else(|| Self::store_error(cx))
    }

    /// The settings the controls show: the store plus pending edits.
    pub fn live_settings(&self, cx: &App) -> Settings {
        self.settings(cx)
    }

    /// The live settings with the edits written but not yet reloaded on top.
    /// While the file is rejected the store never moves on, so pending edits
    /// are not shown.
    fn settings(&self, cx: &App) -> Settings {
        let base = current_settings(cx);
        if Self::store_error(cx).is_some() {
            return base;
        }
        let generation = cx
            .try_global::<SettingsStore>()
            .map_or(0, SettingsStore::generation);
        let paths: Vec<(Vec<&str>, &str)> = self
            .pending
            .iter()
            .filter(|p| p.generation == generation)
            .map(|p| (p.path.iter().map(String::as_str).collect(), p.raw.as_str()))
            .collect();
        let edits: Vec<(&[&str], &str)> = paths.iter().map(|(p, r)| (p.as_slice(), *r)).collect();
        if edits.is_empty() {
            base
        } else {
            overlay(&base, &edits)
        }
    }

    /// Writes `change` and remembers it until the store reloads. A failed
    /// write shows an error notice instead of doing nothing.
    fn apply(&mut self, change: impl SettingChange, cx: &mut Context<Self>) {
        let generation = cx
            .try_global::<SettingsStore>()
            .map_or(0, SettingsStore::generation);
        let path = change.path();
        match change.write(&self.path) {
            Ok(true) => {
                self.error = None;
                // A plugin's own settings (including its exec path) change
                // what its next render shows: drop cached previews so the
                // next draw rebuilds the instance and renders again.
                if path.first().map(String::as_str) == Some("plugins")
                    && let Some(id) = path.get(1)
                    && let Some(previews) = cx.try_global::<LinkPreviews>().cloned()
                {
                    previews.forget_plugin(id, cx);
                }
                // Turning a plugin off closes what it left open (panels in
                // every window, write prompts) so nothing stale can act.
                if let [plugins, id, enabled] = path.as_slice()
                    && plugins.as_str() == "plugins"
                    && enabled.as_str() == "enabled"
                    && change.raw_json() == "false"
                {
                    crate::plugins::ui::disable_plugin(id, cx);
                }
                self.pending
                    .retain(|p| p.generation == generation && p.path != path);
                if Self::store_error(cx).is_none() {
                    self.pending.push(Pending {
                        path,
                        raw: change.raw_json(),
                        generation,
                    });
                }
            }
            Ok(false) => {
                crate::log::error(&format!("settings: {path:?}: the file is not an object"));
                let l = i18n::gpui::localizer(cx);
                self.error = Some(t!(l, "settings-error-not-object").into_owned());
            }
            Err(e) => {
                crate::log::error(&format!("settings: cannot write {path:?}: {e}"));
                let l = i18n::gpui::localizer(cx);
                self.error =
                    Some(t!(l, "settings-error-write", reason = e.to_string()).into_owned());
            }
        }
        self.language_open = false;
        self.device_open = None;
        self.ringtone_open = false;
        self.plugin_version_open = None;
        self.plugin_version_note = None;
        self.ui_font_open = false;
        self.code_font_open = false;
        cx.notify();
    }

    fn select_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page != Page::Calls {
            self.stop_device_tests(cx);
            self.stop_ringtone_preview();
        }
        if page != Page::Advanced {
            self.stop_readout();
        }
        self.page = page;
        if page == Page::Mcp {
            self.load_recent_audit(cx);
        }
        self.language_open = false;
        self.device_open = None;
        self.ringtone_open = false;
        self.plugin_version_open = None;
        self.plugin_version_note = None;
        self.ui_font_open = false;
        self.code_font_open = false;
        self.error = None;
        self.theme_editor = None;
        self.plugin_browser = None;
        cx.notify();
    }

    /// Reads the newest audit entries for the MCP page's table: one query
    /// each time the page opens, never polled.
    pub(crate) fn load_recent_audit(&mut self, cx: &mut Context<Self>) {
        let store = host(cx).audit_store(cx);
        self._mcp_recent_task = Some(cx.spawn(async move |this, cx| {
            let rows = store
                .audit_page(store::AuditQuery {
                    limit: RECENT_AUDIT_ROWS,
                    ..Default::default()
                })
                .await
                .unwrap_or_default();
            this.update(cx, |v, cx| {
                v.mcp_recent = Some(rows);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Runs `f` on this view when `el` is activated by click, Enter or Space.
    fn wire(
        &self,
        el: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let this = cx.entity();
        on_activate_app(el, move |window, cx| {
            this.update(cx, |v, cx| f(v, window, cx));
        })
    }

    /// A small outlined button with `icon` before its label, which runs
    /// `action` in this window.
    pub(crate) fn action_button<A: gpui::Action + 'static>(
        id: &'static str,
        icon: IconName,
        label: String,
        kind: ButtonKind,
        colors: &themes::ThemeColors,
        action: A,
    ) -> gpui::Stateful<gpui::Div> {
        let text = if kind == ButtonKind::Primary {
            colors.text_on_accent
        } else {
            colors.text
        };
        let el = compact(button_frame(id, kind, true, colors))
            .debug_selector(move || id.to_string())
            .gap(metrics::SPACE_3)
            .child(Icon::new(icon).size(metrics::ICON_SIZE_SM).color(text))
            .child(label);
        on_activate_app(el, move |window, cx| {
            window.dispatch_action(action.boxed_clone(), cx)
        })
    }

    fn open_file_button(
        &self,
        id: &'static str,
        label: String,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        Self::action_button(
            id,
            IconName::Code,
            label,
            ButtonKind::Secondary,
            &colors,
            crate::actions::OpenSettingsFile,
        )
    }

    /// The header's search field: it filters the page navigation as you type.
    /// Made on first use; Cmd-F (Ctrl-F elsewhere) focuses it.
    fn search_field(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let placeholder = t!(l, "settings-search-placeholder").into_owned();
        if self.search.is_none() {
            let input = cx.new(TextInput::new);
            let ph = placeholder.clone();
            input.update(cx, |t, _| {
                t.set_single_line(true);
                t.set_placeholder(ph);
                t.set_tab_stop(true);
            });
            let subs = vec![cx.subscribe(&input, |_, _, _: &TextInputEvent, cx| cx.notify())];
            self.search = Some(input);
            self._search_subs = subs;
        }
        let input = self.search.clone().expect("made above");
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        let mac = cfg!(target_os = "macos");
        let binding = if mac { "cmd-f" } else { "ctrl-f" };
        let caps = crate::shortcuts::key_caps(binding, mac);
        let cap = if mac { caps.concat() } else { caps.join(" ") };
        div()
            .id("settings-search")
            .debug_selector(|| "settings-search".into())
            .role(gpui::Role::Search)
            .aria_label(placeholder)
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .w(metrics::LAYOUT_SETTINGS_SEARCH_WIDTH)
            .h(metrics::ruled_rows(
                metrics::LAYOUT_SETTINGS_SEARCH_HEIGHT,
                &[metrics::font_size_sm()],
                2,
            ))
            .px(metrics::LAYOUT_SETTINGS_INSET)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(if focused {
                gpui::transparent_black()
            } else {
                colors.border
            })
            .bg(tokens.bg_sunken)
            .text_size(metrics::font_size_sm())
            .text_color(tokens.text_subtle)
            .when(focused, |d| d.shadow(components::controls::ring(&colors)))
            .child(
                Icon::new(IconName::Search)
                    .size(metrics::ICON_SIZE_BASE)
                    .color(tokens.text_subtle),
            )
            .child(div().flex_1().min_w_0().child(input))
            .child(components::keycap::kbd(
                SharedString::from(cap),
                colors.border,
                tokens.text_subtle,
                cx,
            ))
    }

    fn header(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let left = if cfg!(target_os = "macos") {
            metrics::LAYOUT_TITLEBAR_LIGHTS
        } else {
            metrics::SPACE_6
        };
        let open_label = t!(l, "settings-open-file").into_owned();
        let open = self
            .open_file_button("settings-open-file", open_label.clone(), cx)
            .a11y_button(self.a11y, || open_label);
        let search = self.search_field(window, l, cx);
        crate::titlebar::draggable(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_5)
                .h(metrics::LAYOUT_SETTINGS_HEADER)
                .pl(left)
                .pr(metrics::SPACE_6)
                .bg(colors.surface_background)
                .border_b_1()
                .border_color(colors.border),
        )
        .child(
            div()
                .flex_none()
                .text_size(metrics::font_size_sm())
                .font_weight(metrics::font_weight_semibold())
                .child(t!(l, "settings-title").into_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_center()
                .child(search),
        )
        .child(open)
    }

    fn nav(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let query = self
            .search
            .as_ref()
            .map(|s| s.read(cx).text().trim().to_lowercase())
            .unwrap_or_default();
        let mut items = div().flex().flex_col().gap(metrics::SPACE_1);
        for page in Page::ALL {
            let label = page.label(l);
            if !query.is_empty() && !label.to_lowercase().contains(&query) {
                continue;
            }
            let label = SharedString::from(label);
            let el = nav_item(
                format!("settings-nav-{}", page.id()),
                page.icon(),
                label.clone(),
                self.page == page,
                &colors,
                tokens.text_subtle,
                tokens.accent_soft_text,
            )
            .a11y_tab_button(self.a11y, || label, self.page == page);
            items = items.child(self.wire(el, cx, move |v, _, cx| v.select_page(page, cx)));
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_SETTINGS_NAV)
            .px(metrics::LAYOUT_SETTINGS_INSET)
            .py(metrics::SPACE_5)
            .gap(metrics::SPACE_1)
            .border_r_1()
            .border_color(colors.border)
            .bg(colors.panel_background)
            .child(items)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px(metrics::LAYOUT_SETTINGS_INSET)
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(
                        t!(
                            l,
                            "settings-footer-version",
                            version = self.version.to_string()
                        )
                        .into_owned(),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(
                                t!(
                                    l,
                                    "settings-footer-file",
                                    path = config_dir_text(&self.path)
                                )
                                .into_owned(),
                            ),
                    ),
            )
    }

    /// Replaces the header search text (tests and the page). The field is
    /// made on first use, as the header does.
    pub fn set_search_query(&mut self, q: &str, cx: &mut Context<Self>) {
        if self.search.is_none() {
            self.search = Some(cx.new(TextInput::new));
        }
        let search = self.search.clone().expect("made above");
        search.update(cx, |t, cx| t.set_text(q, cx));
        cx.notify();
    }

    fn page_header(
        title: String,
        subtitle: Option<String>,
        colors: &themes::ThemeColors,
    ) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .text_size(metrics::font_size_3xl())
                    .font_weight(metrics::font_weight_bold())
                    .child(title),
            )
            .children(subtitle.map(|s| {
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(s)
            }))
    }

    fn general(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let (subtle, hairline) = (tokens.text_subtle, tokens.border_subtle);
        let m = GeneralModel::from_settings(&self.settings(cx));
        let locales = i18n::LocaleSet::embedded();

        // Language: the select with its open list.
        let current = match &m.locale {
            LocaleSetting::System => {
                let name = locales
                    .locales
                    .iter()
                    .find(|i| i.code.language == l.locale().language)
                    .map(|i| i.name.clone());
                match name {
                    Some(name) => {
                        t!(l, "settings-language-system-named", language = name).into_owned()
                    }
                    None => t!(l, "settings-language-system").into_owned(),
                }
            }
            LocaleSetting::Code(c) => locales
                .locales
                .iter()
                .find(|i| i.code.to_string() == *c)
                .map(|i| i.name.clone())
                .unwrap_or_else(|| c.clone()),
        };
        let current = SharedString::from(current);
        let trigger = self.wire(
            select_trigger(
                "settings-language",
                current.clone(),
                self.language_open,
                &colors,
            )
            .a11y_select(
                self.a11y,
                || t!(l, "settings-language-label").into_owned(),
                || current,
                self.language_open,
            ),
            cx,
            |v, _, cx| {
                v.language_open = !v.language_open;
                cx.notify();
            },
        );
        // Row 0 is "System default"; the rest follow the locale list.
        let mut names: Vec<SharedString> =
            vec![t!(l, "settings-language-system").into_owned().into()];
        names.extend(
            locales
                .locales
                .iter()
                .map(|i| SharedString::from(i.name.clone())),
        );
        let choices: Vec<LocaleSetting> = std::iter::once(LocaleSetting::System)
            .chain(
                locales
                    .locales
                    .iter()
                    .map(|i| LocaleSetting::Code(i.code.to_string())),
            )
            .collect();
        let codes: Vec<String> = locales.locales.iter().map(|i| i.code.to_string()).collect();
        let current_row = choices.iter().position(|c| *c == m.locale);
        let (pick, close) = (cx.entity(), cx.entity());
        let language = searchable_select(
            "settings-language",
            trigger,
            self.language_open,
            &names,
            current_row,
            |i| match i {
                0 => "settings-language-system".into(),
                n => format!("settings-language-{}", codes[n - 1]).into(),
            },
            &colors,
            move |i, _, cx| {
                let choice = choices[i].clone();
                pick.update(cx, |v, cx| v.apply(GeneralChange::Locale(choice), cx))
            },
            move |_, cx| {
                close.update(cx, |v, cx| {
                    v.language_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );
        let language_body = settings_row(
            t!(l, "settings-language-label").into_owned(),
            None,
            language,
            &colors,
            subtle,
        );

        let login = self.wire(
            switch(
                "settings-login",
                m.launch_at_login,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-login-label").into_owned(),
                m.launch_at_login,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).launch_at_login;
                v.apply(GeneralChange::LaunchAtLogin(on), cx)
            },
        );
        let restore = self.wire(
            switch(
                "settings-restore-windows",
                m.restore_windows,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-restore-label").into_owned(),
                m.restore_windows,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).windows.restore;
                v.apply(GeneralChange::RestoreWindows(on), cx)
            },
        );
        let tray = self.wire(
            switch(
                "settings-tray",
                m.tray,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-tray-label").into_owned(),
                m.tray,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).tray;
                v.apply(GeneralChange::Tray(on), cx)
            },
        );
        let tray_body = settings_row(
            t!(l, "settings-tray-label").into_owned(),
            Some(t!(l, "settings-tray-help").into_owned().into()),
            tray,
            &colors,
            subtle,
        );
        let startup_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-login-label").into_owned(),
                // Where a hidden start leaves the icon: the menu bar on
                // macOS, the system tray on Linux.
                Some(
                    match self.desktop_icon {
                        DesktopIcon::Tray => t!(l, "settings-login-help-tray"),
                        _ => t!(l, "settings-login-help"),
                    }
                    .into_owned()
                    .into(),
                ),
                login,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-restore-label").into_owned(),
                Some(t!(l, "settings-restore-help").into_owned().into()),
                restore,
                &colors,
                subtle,
            ));

        // Links: the switch where Parla can be the handler, else why not.
        let links_status = self
            .link_handler
            .unwrap_or_else(|| host(cx).link_handler_status(cx));
        let thumb = themes::parla_tokens(cx.theme()).switch_thumb;
        let links_row = match links_status {
            app_core::link_handler::LinkHandlerStatus::Available => settings_row(
                t!(l, "settings-links-label").into_owned(),
                Some(t!(l, "settings-links-help").into_owned().into()),
                self.wire(
                    switch("settings-open-links", m.open_links, &colors, thumb).a11y_switch(
                        self.a11y,
                        || t!(l, "settings-links-label").into_owned(),
                        m.open_links,
                    ),
                    cx,
                    |v, _, cx| {
                        let on = !v.settings(cx).links.open_in_parla;
                        v.apply(GeneralChange::OpenLinks(on), cx)
                    },
                ),
                &colors,
                subtle,
            ),
            app_core::link_handler::LinkHandlerStatus::Unavailable(why) => {
                let reason = match why {
                    app_core::link_handler::Unavailable::NotBundled => {
                        t!(l, "settings-links-unavailable-bundle")
                    }
                    app_core::link_handler::Unavailable::Linux => {
                        t!(l, "settings-links-unavailable-linux")
                    }
                    app_core::link_handler::Unavailable::Windows => {
                        t!(l, "settings-links-unavailable-windows")
                    }
                }
                .into_owned();
                settings_row(
                    t!(l, "settings-links-label").into_owned(),
                    Some(reason.into()),
                    components::settings_controls::switch_unavailable(
                        "settings-open-links",
                        &colors,
                        thumb,
                        l,
                    )
                    .a11y_switch(
                        self.a11y,
                        || t!(l, "settings-links-label").into_owned(),
                        false,
                    ),
                    &colors,
                    subtle,
                )
                .debug_selector(|| "settings-open-links-unavailable".into())
            }
        };

        let menu_strip = |cx: &mut Context<Self>, dots: usize, app: bool| {
            let mut strip = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_end()
                .gap(metrics::SPACE_3)
                .h(metrics::LAYOUT_SETTINGS_MENU_STRIP)
                .px(metrics::SPACE_3)
                .rounded(metrics::RADIUS_2XS)
                .border_1()
                .border_color(colors.border)
                .bg(tokens.bg_sunken);
            for _ in 0..dots {
                strip = strip.child(
                    div()
                        .flex_none()
                        .size(metrics::SPACE_4)
                        .rounded(metrics::RADIUS_XS)
                        .bg(tokens.text_subtle.opacity(0.5)),
                );
            }
            if app {
                strip = strip.child(components::logo::logo(metrics::ICON_SIZE_SM, cx));
            }
            strip.into_any_element()
        };
        let dock_card = |this: &Self,
                         cx: &mut Context<Self>,
                         id: &'static str,
                         title: String,
                         desc: String,
                         art: gpui::AnyElement,
                         value: DockIcon| {
            let title = SharedString::from(title);
            let el = choice_card_with_art(
                id,
                title.clone(),
                desc,
                Some(art),
                m.dock_icon == value,
                &colors,
                subtle,
            )
            .min_w_0()
            .a11y_radio(this.a11y, || title, m.dock_icon == value);
            this.wire(el, cx, move |v, _, cx| {
                v.apply(GeneralChange::DockIcon(value), cx)
            })
        };
        let art_always = menu_strip(cx, 2, true);
        let art_window = menu_strip(cx, 2, true);
        let art_never = menu_strip(cx, 3, false);
        let dock_body = div()
            .flex()
            .gap(metrics::SPACE_5)
            .child(dock_card(
                self,
                cx,
                "settings-dock-always",
                t!(l, "settings-dock-always").into_owned(),
                t!(l, "settings-dock-always-desc").into_owned(),
                art_always,
                DockIcon::Always,
            ))
            .child(dock_card(
                self,
                cx,
                "settings-dock-window",
                t!(l, "settings-dock-window").into_owned(),
                t!(l, "settings-dock-window-desc").into_owned(),
                art_window,
                DockIcon::WithWindow,
            ))
            .child(dock_card(
                self,
                cx,
                "settings-dock-never",
                t!(l, "settings-dock-never").into_owned(),
                t!(l, "settings-dock-never-desc").into_owned(),
                art_never,
                DockIcon::Never,
            ));

        let clock_seg =
            |this: &Self, cx: &mut Context<Self>, id: &'static str, label: String, value: Clock| {
                let label = SharedString::from(label);
                let el = segment(id, label.clone(), m.clock == value, &colors).a11y_radio(
                    this.a11y,
                    || label,
                    m.clock == value,
                );
                this.wire(el, cx, move |v, _, cx| {
                    v.apply(GeneralChange::Clock(value), cx)
                })
            };
        let clock = segmented(
            [
                clock_seg(
                    self,
                    cx,
                    "settings-clock-24h",
                    t!(l, "settings-clock-24").into_owned(),
                    Clock::H24,
                ),
                clock_seg(
                    self,
                    cx,
                    "settings-clock-12h",
                    t!(l, "settings-clock-12").into_owned(),
                    Clock::H12,
                ),
            ],
            &colors,
        );
        let image_seg = |this: &Self,
                         cx: &mut Context<Self>,
                         id: &'static str,
                         label: String,
                         value: InlineImages| {
            let label = SharedString::from(label);
            let el = segment(id, label.clone(), m.inline_images == value, &colors).a11y_radio(
                this.a11y,
                || label,
                m.inline_images == value,
            );
            this.wire(el, cx, move |v, _, cx| {
                v.apply(GeneralChange::InlineImages(value), cx)
            })
        };
        let images = segmented(
            [
                image_seg(
                    self,
                    cx,
                    "settings-images-always",
                    t!(l, "settings-images-always").into_owned(),
                    InlineImages::Always,
                ),
                image_seg(
                    self,
                    cx,
                    "settings-images-click",
                    t!(l, "settings-images-click").into_owned(),
                    InlineImages::OnClick,
                ),
                image_seg(
                    self,
                    cx,
                    "settings-images-never",
                    t!(l, "settings-images-never").into_owned(),
                    InlineImages::Never,
                ),
            ],
            &colors,
        );
        let messages_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-clock-label").into_owned(),
                None,
                clock,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-images-label").into_owned(),
                None,
                images,
                &colors,
                subtle,
            ));

        let auto = self.wire(
            switch(
                "settings-updates-auto",
                m.updates_check,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-updates-auto").into_owned(),
                m.updates_check,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).updates.check;
                v.apply(GeneralChange::UpdatesCheck(on), cx)
            },
        );
        let channel_seg =
            |this: &Self,
             cx: &mut Context<Self>,
             id: &'static str,
             label: String,
             value: UpdateChannel| {
                let label = SharedString::from(label);
                let el = segment(id, label.clone(), m.updates_channel == value, &colors)
                    .a11y_radio(this.a11y, || label, m.updates_channel == value);
                this.wire(el, cx, move |v, _, cx| {
                    v.apply(GeneralChange::UpdatesChannel(value), cx)
                })
            };
        let channel = components::settings_controls::segmented_group(
            "settings-updates-channel",
            t!(l, "settings-updates-channel").into_owned(),
            [
                channel_seg(
                    self,
                    cx,
                    "settings-updates-channel-stable",
                    t!(l, "settings-updates-channel-stable").into_owned(),
                    UpdateChannel::Stable,
                ),
                channel_seg(
                    self,
                    cx,
                    "settings-updates-channel-beta",
                    t!(l, "settings-updates-channel-beta").into_owned(),
                    UpdateChannel::Beta,
                ),
            ],
            &colors,
        );
        let check_label = t!(l, "settings-updates-check-now").into_owned();
        let check_now = Self::action_button(
            "settings-check-now",
            IconName::Refresh,
            check_label.clone(),
            ButtonKind::Secondary,
            &colors,
            crate::actions::CheckForUpdates,
        )
        .a11y_button(self.a11y, || check_label);
        // "Latest" only while no newer release is on offer.
        let offered = host(cx).update_offered(cx);
        let version = self.version.to_string();
        let mut status = if offered {
            t!(l, "settings-updates-current", version = version)
        } else {
            t!(l, "settings-updates-status", version = version)
        }
        .into_owned();
        // The last check, from the update manager's in-memory timestamp (no
        // disk read); nothing is shown before a check has happened.
        if let Some(ts) = host(cx)
            .update_last_attempt(cx)
            .and_then(|t| jiff::Timestamp::from_second(t).ok())
        {
            let tz = jiff::tz::TimeZone::system();
            let time = l.time(ts, &tz, components::message_row::hour_cycle(m.clock));
            let today = ts.to_zoned_datetime(tz.clone()).date()
                == components::now(cx).to_zoned_datetime(tz).date();
            let checked = if today {
                t!(l, "settings-updates-checked-today", time = time)
            } else {
                t!(l, "settings-updates-checked", time = time)
            };
            status = t!(
                l,
                "settings-updates-status-checked",
                status = status,
                checked = checked.into_owned()
            )
            .into_owned();
        }
        let status_row = div()
            .debug_selector(|| "settings-updates-status-row".into())
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .min_h(metrics::layout_row_cozy())
            .child(if offered {
                Icon::new(IconName::Info)
                    .size(metrics::ICON_SIZE_MD)
                    .color(colors.text_muted)
            } else {
                Icon::new(IconName::CheckCircle)
                    .size(metrics::ICON_SIZE_MD)
                    .color(cx.theme().status().success)
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(status),
            )
            .child(check_now);
        let updates_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-updates-auto").into_owned(),
                None,
                auto,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-updates-channel").into_owned(),
                Some(t!(l, "settings-updates-channel-help").into_owned().into()),
                channel,
                &colors,
                subtle,
            ))
            .child(status_row);

        let section = |title: &str, desc: &str, body: gpui::Div, first: bool| {
            settings_section(
                l.format("parla", title, None).into_owned(),
                l.format("parla", desc, None).into_owned(),
                body,
                first,
                &colors,
                subtle,
                hairline,
            )
        };
        let mut page = div()
            .flex()
            .flex_col()
            .child(Self::page_header(
                t!(l, "settings-general-title").into_owned(),
                Some(t!(l, "settings-general-subtitle").into_owned()),
                &colors,
            ))
            .child(div().h(metrics::SPACE_4))
            .child(section(
                "settings-language-title",
                "settings-language-desc",
                language_body,
                true,
            ))
            .child(section(
                "settings-startup-title",
                "settings-startup-desc",
                div().child(startup_body),
                false,
            ));
        match self.desktop_icon {
            DesktopIcon::Dock => {
                page = page.child(section(
                    "settings-dock-title",
                    "settings-dock-desc",
                    dock_body,
                    false,
                ));
            }
            DesktopIcon::Tray => {
                page = page.child(section(
                    "settings-tray-title",
                    "settings-tray-desc",
                    div().child(tray_body),
                    false,
                ));
            }
            DesktopIcon::Hidden => {}
        }
        page.child(section(
            "settings-links-title",
            "settings-links-desc",
            div().child(links_row),
            false,
        ))
        .child(section(
            "settings-messages-title",
            "settings-messages-desc",
            messages_body,
            false,
        ))
        .child(section(
            "settings-updates-title",
            "settings-updates-desc",
            updates_body,
            false,
        ))
        .pb(metrics::SPACE_8)
    }

    /// One section of a page, with the strings of `title` and `desc`.
    fn section(
        l: &i18n::Localizer,
        title: &str,
        desc: &str,
        body: impl IntoElement,
        first: bool,
        cx: &App,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        settings_section(
            l.format("parla", title, None).into_owned(),
            l.format("parla", desc, None).into_owned(),
            body,
            first,
            &colors,
            tokens.text_subtle,
            tokens.border_subtle,
        )
    }

    /// [`Self::section`] for a destructive area: the title and the box around
    /// its rows in the danger colour (the SettingsAdvanced board's danger zone).
    fn danger_section(
        l: &i18n::Localizer,
        title: &str,
        desc: &str,
        body: impl IntoElement,
        first: bool,
        cx: &App,
    ) -> gpui::Div {
        let tokens = themes::parla_tokens(cx.theme());
        settings_danger_section(
            l.format("parla", title, None).into_owned(),
            l.format("parla", desc, None).into_owned(),
            body,
            first,
            tokens.text_subtle,
            tokens.border_subtle,
            cx.theme().status().error,
        )
    }

    fn appearance(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let m = AppearanceModel::from_settings(&self.settings(cx));

        let mode_seg = |this: &Self,
                        cx: &mut Context<Self>,
                        id: &'static str,
                        icon: IconName,
                        label: String,
                        v: ThemeMode| {
            let label = SharedString::from(label);
            let el = segment_icon(id, icon, label.clone(), m.mode == v, &colors).a11y_radio(
                this.a11y,
                || label,
                m.mode == v,
            );
            this.wire(el, cx, move |v_, _, cx| {
                v_.apply(AppearanceChange::ThemeMode(v), cx)
            })
        };
        let mode = segmented(
            [
                mode_seg(
                    self,
                    cx,
                    "settings-theme-mode-system",
                    IconName::Monitor,
                    t!(l, "settings-theme-system").into_owned(),
                    ThemeMode::System,
                ),
                mode_seg(
                    self,
                    cx,
                    "settings-theme-mode-light",
                    IconName::Sun,
                    t!(l, "settings-theme-light").into_owned(),
                    ThemeMode::Light,
                ),
                mode_seg(
                    self,
                    cx,
                    "settings-theme-mode-dark",
                    IconName::Moon,
                    t!(l, "settings-theme-dark").into_owned(),
                    ThemeMode::Dark,
                ),
            ],
            &colors,
        )
        .self_start();

        // One card per registered theme: the built-ins and the user's.
        let mut cards = div().flex().flex_wrap().gap(metrics::SPACE_5);
        for theme in ThemeRegistry::global(cx).list() {
            let light = theme.appearance == Appearance::Light;
            let name = theme.name.to_string();
            let chosen = self.settings(cx).theme;
            // Mark what renders: under "Increase contrast" that is the high
            // contrast pair unless the user chose a theme.
            let (light_name, dark_name) = themes::rendered_names(cx, &chosen);
            let selected = theme_card_selected(chosen.mode, &light_name, &dark_name, &name);
            let tk = themes::parla_tokens(&theme);
            let preview = ThemePreview {
                background: theme.colors().background,
                sidebar: tk.sidebar_background,
                sidebar_text: tk.sidebar_text,
                text: theme.colors().text,
                accent: theme.colors().element_background,
            };
            let kind = match theme.kind() {
                ThemeKind::Brand | ThemeKind::HighContrast => {
                    t!(l, "settings-theme-kind-built-in").into_owned()
                }
                ThemeKind::User => t!(l, "settings-theme-kind-yours").into_owned(),
            };
            let el = theme_card(
                format!("settings-theme-{}", slug(&name)),
                name.clone(),
                kind,
                selected,
                preview,
                &colors,
                subtle,
            )
            .a11y_radio(self.a11y, || name.clone(), selected);
            cards = cards.child(self.wire(el, cx, move |v, _, cx| {
                v.pick_theme(&name, light, cx);
            }));
        }
        let import_label = t!(l, "settings-theme-import").into_owned();
        let import = self.wire(
            import_theme_card("settings-theme-import", import_label.clone(), &colors)
                .a11y_button(self.a11y, || import_label),
            cx,
            |v, window, cx| v.import_theme(window, cx),
        );
        cards = cards.child(import);
        let edit = theme_editor_page::edit_button(self, l, cx);
        let theme_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_6)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .child(mode)
                    .child(div().flex_1())
                    .child(edit),
            )
            .child(cards);

        let dens = |this: &Self,
                    cx: &mut Context<Self>,
                    id: &'static str,
                    title: String,
                    rows: usize,
                    value: Density| {
            let title = SharedString::from(title);
            let el = density_card(
                id,
                title.clone(),
                rows,
                value == Density::Cozy,
                m.density == value,
                &colors,
            )
            .a11y_radio(this.a11y, || title, m.density == value);
            this.wire(el, cx, move |v, _, cx| {
                v.apply(AppearanceChange::Density(value), cx)
            })
        };
        let density_body = div()
            .flex()
            .gap(metrics::SPACE_5)
            .child(dens(
                self,
                cx,
                "settings-density-compact",
                t!(l, "settings-density-compact").into_owned(),
                3,
                Density::Compact,
            ))
            .child(dens(
                self,
                cx,
                "settings-density-cozy",
                t!(l, "settings-density-cozy").into_owned(),
                2,
                Density::Cozy,
            ));

        let motion_seg = |this: &Self,
                          cx: &mut Context<Self>,
                          id: &'static str,
                          label: String,
                          v: ReduceMotion| {
            let label = SharedString::from(label);
            let el = segment(id, label.clone(), m.reduce_motion == v, &colors).a11y_radio(
                this.a11y,
                || label,
                m.reduce_motion == v,
            );
            this.wire(el, cx, move |v_, _, cx| {
                v_.apply(AppearanceChange::ReduceMotion(v), cx)
            })
        };
        let motion_seg_control = segmented_group(
            "settings-motion",
            t!(l, "settings-motion-row").into_owned(),
            [
                motion_seg(
                    self,
                    cx,
                    "settings-motion-system",
                    t!(l, "settings-motion-system").into_owned(),
                    ReduceMotion::System,
                ),
                motion_seg(
                    self,
                    cx,
                    "settings-motion-on",
                    t!(l, "settings-motion-on").into_owned(),
                    ReduceMotion::On,
                ),
                motion_seg(
                    self,
                    cx,
                    "settings-motion-off",
                    t!(l, "settings-motion-off").into_owned(),
                    ReduceMotion::Off,
                ),
            ],
            &colors,
        )
        .self_start();
        let motion_body = settings_row(
            t!(l, "settings-motion-row").into_owned(),
            Some(t!(l, "settings-motion-row-desc").into_owned().into()),
            motion_seg_control,
            &colors,
            subtle,
        );

        // Typography: interface font, text size and code font.
        let fonts = self.font_names(cx);
        let ui_family = m.ui_font_family.clone();
        let ui_trigger = self.wire(
            select_trigger(
                "settings-font-interface",
                ui_family.clone(),
                self.ui_font_open,
                &colors,
            )
            .a11y_select(
                self.a11y,
                || t!(l, "settings-font-interface").into_owned(),
                || ui_family.clone(),
                self.ui_font_open,
            ),
            cx,
            |v, _, cx| {
                v.ui_font_open = !v.ui_font_open;
                v.code_font_open = false;
                cx.notify();
            },
        );
        let (pick, close) = (cx.entity(), cx.entity());
        let ui_names = fonts.clone();
        let ui_current = fonts.iter().position(|n| n.as_ref() == ui_family.as_str());
        let ui_select = searchable_select(
            "settings-font-interface",
            ui_trigger,
            self.ui_font_open,
            &fonts,
            ui_current,
            |i| format!("settings-font-interface-{i}").into(),
            &colors,
            move |i, _, cx| {
                let family = ui_names[i].to_string();
                pick.update(cx, |v, cx| {
                    v.apply(AppearanceChange::UiFontFamily(family), cx)
                })
            },
            move |_, cx| {
                close.update(cx, |v, cx| {
                    v.ui_font_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );

        let code_family = m.buffer_font_family.clone();
        let code_trigger = self.wire(
            select_trigger(
                "settings-font-code",
                code_family.clone(),
                self.code_font_open,
                &colors,
            )
            .font_family(gpui::SharedString::from(themes::fonts(cx).mono.to_string()))
            .a11y_select(
                self.a11y,
                || t!(l, "settings-font-code").into_owned(),
                || code_family.clone(),
                self.code_font_open,
            ),
            cx,
            |v, _, cx| {
                v.code_font_open = !v.code_font_open;
                v.ui_font_open = false;
                cx.notify();
            },
        );
        let (pick, close) = (cx.entity(), cx.entity());
        let code_names = fonts.clone();
        let code_current = fonts
            .iter()
            .position(|n| n.as_ref() == code_family.as_str());
        let code_select = searchable_select(
            "settings-font-code",
            code_trigger,
            self.code_font_open,
            &fonts,
            code_current,
            |i| format!("settings-font-code-{i}").into(),
            &colors,
            move |i, _, cx| {
                let family = code_names[i].to_string();
                pick.update(cx, |v, cx| {
                    v.apply(AppearanceChange::BufferFontFamily(family), cx)
                })
            },
            move |_, cx| {
                close.update(cx, |v, cx| {
                    v.code_font_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );

        let this = cx.entity();
        let set_size = Rc::new(move |size: f32, _: &mut Window, cx: &mut App| {
            this.update(cx, |v, cx| v.apply(AppearanceChange::UiFontSize(size), cx));
        }) as Rc<dyn Fn(f32, &mut Window, &mut App)>;
        let size = m.ui_font_size;
        let (min_size, max_size) = UI_FONT_SIZE_RANGE;
        let size_label = t!(l, "settings-typography-px", size = size).into_owned();
        let text_size = slider(
            "settings-text-size",
            t!(l, "settings-text-size").into_owned(),
            size_label.clone(),
            min_size,
            max_size,
            1.0,
            size,
            &colors,
            colors.element_background,
            set_size,
        );
        let text_size_row = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .min_h(metrics::layout_row_cozy())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(t!(l, "settings-text-size").into_owned()),
            )
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child("A"),
            )
            .child(text_size)
            .child(
                div()
                    .text_size(metrics::font_size_xl())
                    .text_color(subtle)
                    .child("A"),
            )
            .child(
                div()
                    .min_w(metrics::SPACE_10)
                    .text_center()
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text)
                    .child(size_label),
            );
        let typography_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .max_w(metrics::LAYOUT_SETTINGS_CONTENT_MAX)
            .child(settings_row(
                t!(l, "settings-font-interface").into_owned(),
                None,
                ui_select,
                &colors,
                subtle,
            ))
            .child(text_size_row)
            .child(settings_row(
                t!(l, "settings-font-code").into_owned(),
                None,
                code_select,
                &colors,
                subtle,
            ));

        let current = self.settings(cx);
        // The built-in high contrast themes keep their own accent (7:1).
        let presets_on = themes::accent_presets_apply(cx);
        let mut swatches = div().flex().flex_wrap().gap(metrics::SPACE_6);
        for p in AccentPreset::ALL {
            let name = match p {
                AccentPreset::Brand => t!(l, "settings-accent-brand"),
                AccentPreset::Ember => t!(l, "settings-accent-ember"),
                AccentPreset::Amber => t!(l, "settings-accent-amber"),
                AccentPreset::Coral => t!(l, "settings-accent-coral"),
                AccentPreset::Ink => t!(l, "settings-accent-ink"),
            }
            .into_owned();
            let name = SharedString::from(name);
            let el = components::settings_controls::accent_swatch(
                format!("settings-accent-{}", p.as_str()),
                name.clone(),
                themes::accent_swatch(cx, &current, p),
                m.accent == p,
                presets_on,
                &colors,
            )
            .a11y_radio(self.a11y, || name, m.accent == p);
            swatches = if presets_on {
                swatches.child(self.wire(el, cx, move |v, _, cx| {
                    v.apply(AppearanceChange::Accent(p), cx)
                }))
            } else {
                swatches.child(components::settings_controls::disabled(el, l))
            };
        }
        let swatches = if presets_on {
            swatches
        } else {
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(swatches)
                .child(
                    div()
                        .debug_selector(|| "settings-accent-high-contrast".into())
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(t!(l, "settings-accent-high-contrast").into_owned()),
                )
        };

        let icon_seg = |this: &Self, cx: &mut Context<Self>, v: AppIconStyle| {
            let label = match v {
                AppIconStyle::Auto => t!(l, "settings-app-icon-auto"),
                AppIconStyle::Light => t!(l, "settings-app-icon-light"),
                AppIconStyle::Dark => t!(l, "settings-app-icon-dark"),
                AppIconStyle::Themed => t!(l, "settings-app-icon-themed"),
            }
            .into_owned();
            let id = format!("settings-app-icon-{}", v.as_str());
            let label = SharedString::from(label);
            let el = segment(id, label.clone(), m.app_icon == v, &colors).a11y_radio(
                this.a11y,
                || label,
                m.app_icon == v,
            );
            this.wire(el, cx, move |v_, _, cx| {
                v_.apply(AppearanceChange::AppIcon(v), cx)
            })
        };
        let app_icon_body =
            segmented(AppIconStyle::ALL.map(|v| icon_seg(self, cx, v)), &colors).self_start();

        let unreads = self.wire(
            switch(
                "settings-sidebar-unreads",
                m.show_unreads,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-sidebar-unreads").into_owned(),
                m.show_unreads,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).sidebar.show_unreads_section;
                v.apply(AppearanceChange::SidebarUnreads(on), cx)
            },
        );
        let avatars = self.wire(
            switch(
                "settings-messages-avatars",
                m.show_avatars,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-messages-avatars").into_owned(),
                m.show_avatars,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).messages.show_avatars;
                v.apply(AppearanceChange::ShowAvatars(on), cx)
            },
        );
        let sort_seg = |this: &Self,
                        cx: &mut Context<Self>,
                        id: &'static str,
                        label: String,
                        v: SidebarSort| {
            let label = SharedString::from(label);
            let el = segment(id, label.clone(), m.sort == v, &colors).a11y_radio(
                this.a11y,
                || label,
                m.sort == v,
            );
            this.wire(el, cx, move |v_, _, cx| {
                v_.apply(AppearanceChange::SidebarSort(v), cx)
            })
        };
        let sort = segmented(
            [
                sort_seg(
                    self,
                    cx,
                    "settings-sidebar-sort-alpha",
                    t!(l, "settings-sidebar-sort-alpha").into_owned(),
                    SidebarSort::Alphabetical,
                ),
                sort_seg(
                    self,
                    cx,
                    "settings-sidebar-sort-recent",
                    t!(l, "settings-sidebar-sort-recent").into_owned(),
                    SidebarSort::Recent,
                ),
            ],
            &colors,
        );
        let key_seg =
            |this: &Self, cx: &mut Context<Self>, id: &'static str, label: &Glyphs, v: SendKey| {
                let name = match v {
                    SendKey::Enter => "settings-send-key-enter",
                    SendKey::CmdEnter if cfg!(target_os = "macos") => {
                        "settings-send-key-cmd-enter-mac"
                    }
                    SendKey::CmdEnter => "settings-send-key-cmd-enter",
                };
                let el = segment_keys(id, label, m.send_key == v, &colors).a11y_radio(
                    this.a11y,
                    || l.format("parla", name, None).into_owned(),
                    m.send_key == v,
                );
                this.wire(el, cx, move |v_, _, cx| {
                    v_.apply(AppearanceChange::SendKey(v), cx)
                })
            };
        let cmd_label = Glyphs::new(
            if cfg!(target_os = "macos") {
                t!(l, "settings-send-key-cmd-enter-mac").into_owned()
            } else {
                t!(l, "settings-send-key-cmd-enter").into_owned()
            },
            cx,
        );
        let enter_label = Glyphs::new(t!(l, "settings-send-key-enter").into_owned(), cx);
        let send_key_seg = segmented(
            [
                key_seg(
                    self,
                    cx,
                    "settings-send-key-enter",
                    &enter_label,
                    SendKey::Enter,
                ),
                key_seg(
                    self,
                    cx,
                    "settings-send-key-cmd-enter",
                    &cmd_label,
                    SendKey::CmdEnter,
                ),
            ],
            &colors,
        )
        .self_start();
        let composer_body = settings_row_keys(
            t!(l, "settings-send-key-row").into_owned(),
            &Glyphs::new(t!(l, "settings-send-key-row-desc").into_owned(), cx),
            send_key_seg,
            &colors,
            subtle,
        );
        let sidebar_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(settings_row(
                t!(l, "settings-sidebar-unreads").into_owned(),
                None,
                unreads,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-messages-avatars").into_owned(),
                None,
                avatars,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-sidebar-sort").into_owned(),
                None,
                sort,
                &colors,
                subtle,
            ));

        div()
            .flex()
            .flex_col()
            .child(Self::page_header(
                t!(l, "settings-appearance-title").into_owned(),
                Some(t!(l, "settings-appearance-subtitle").into_owned()),
                &colors,
            ))
            .child(div().h(metrics::SPACE_4))
            .child(Self::section(
                l,
                "settings-theme-title",
                "settings-theme-desc",
                theme_body,
                true,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-accent-title",
                "settings-accent-desc",
                swatches,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-app-icon-title",
                "settings-app-icon-desc",
                app_icon_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-density-title",
                "settings-density-desc",
                density_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-typography-title",
                "settings-typography-desc",
                typography_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-sidebar-title",
                "settings-sidebar-desc",
                sidebar_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-composer-title",
                "settings-composer-desc",
                composer_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-motion-title",
                "settings-motion-desc",
                motion_body,
                false,
                cx,
            ))
            .pb(metrics::SPACE_7)
    }

    /// The pinned bar under the Appearance page: what the page writes, a way
    /// back to the defaults and, once the theme editor exists, its shortcut.
    fn appearance_footer(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let reset_label = t!(l, "settings-appearance-reset").into_owned();
        let reset = self.wire(
            Self::ghost_button(
                "settings-appearance-reset",
                None,
                reset_label.clone(),
                &colors,
            )
            .a11y_button(self.a11y, || reset_label),
            cx,
            |v, window, cx| v.reset_appearance(window, cx),
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_9)
            .py(metrics::SPACE_5)
            .border_t_1()
            .border_color(colors.border)
            .bg(colors.background)
            .child(
                div().flex_none().child(
                    Icon::new(IconName::File)
                        .size(metrics::ICON_SIZE_MD)
                        .color(tokens.signal),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-appearance-footer").into_owned()),
            )
            .child(reset)
    }

    /// A small button with no fill or border (the boards' `btn-ghost`), with
    /// an optional icon before its label.
    pub(crate) fn ghost_button(
        id: &'static str,
        icon: Option<IconName>,
        label: String,
        colors: &themes::ThemeColors,
    ) -> gpui::Stateful<gpui::Div> {
        compact(button_frame(id, ButtonKind::Secondary, true, colors))
            .debug_selector(move || id.to_string())
            .gap(metrics::SPACE_3)
            .bg(gpui::transparent_black())
            .border_color(gpui::transparent_black())
            .hover(|d| d.bg(colors.element_hover))
            .children(icon.map(|i| Icon::new(i).size(metrics::ICON_SIZE_SM).color(colors.text)))
            .child(label)
    }

    /// Puts every Appearance key back to its default, writing only the ones
    /// that differ.
    fn reset_appearance(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let now = self.settings(cx);
        let d = Settings::default();
        if now.theme.mode != d.theme.mode {
            self.apply(AppearanceChange::ThemeMode(d.theme.mode), cx);
        }
        if now.theme.light != d.theme.light {
            self.apply(AppearanceChange::ThemeLight(d.theme.light.clone()), cx);
        }
        if now.theme.dark != d.theme.dark {
            self.apply(AppearanceChange::ThemeDark(d.theme.dark.clone()), cx);
        }
        if now.density != d.density {
            self.apply(AppearanceChange::Density(d.density), cx);
        }
        if now.reduce_motion != d.reduce_motion {
            self.apply(AppearanceChange::ReduceMotion(d.reduce_motion), cx);
        }
        if now.accent_preset != d.accent_preset {
            self.apply(AppearanceChange::Accent(d.accent_preset), cx);
        }
        if now.app_icon != d.app_icon {
            self.apply(AppearanceChange::AppIcon(d.app_icon), cx);
        }
        if now.send_key != d.send_key {
            self.apply(AppearanceChange::SendKey(d.send_key), cx);
        }
        if now.sidebar.show_unreads_section != d.sidebar.show_unreads_section {
            self.apply(
                AppearanceChange::SidebarUnreads(d.sidebar.show_unreads_section),
                cx,
            );
        }
        if now.sidebar.sort != d.sidebar.sort {
            self.apply(AppearanceChange::SidebarSort(d.sidebar.sort), cx);
        }
        if now.messages.show_avatars != d.messages.show_avatars {
            self.apply(AppearanceChange::ShowAvatars(d.messages.show_avatars), cx);
        }
        // The fonts are removed, not written as defaults: a set key wins over
        // the theme, and reset lets the theme apply again.
        let text = |v: &str| serde_json::Value::from(v).to_string();
        self.unset("ui_font_family", text(&d.ui_font_family), cx);
        self.unset("ui_font_size", d.ui_font_size.to_string(), cx);
        self.unset("buffer_font_family", text(&d.buffer_font_family), cx);
    }

    /// Removes the top-level `key` from the settings file; the page shows
    /// `default` until the store reloads.
    fn unset(&mut self, key: &str, default: String, cx: &mut Context<Self>) {
        match settings::remove_key_in_file(&self.path, &[key]) {
            // Not in the file: nothing to show differently.
            Ok(false) => {}
            Ok(true) => {
                let generation = cx
                    .try_global::<SettingsStore>()
                    .map_or(0, SettingsStore::generation);
                let path = vec![key.to_string()];
                self.pending
                    .retain(|p| p.generation == generation && p.path != path);
                if Self::store_error(cx).is_none() {
                    self.pending.push(Pending {
                        path,
                        raw: default,
                        generation,
                    });
                }
                cx.notify();
            }
            Err(e) => {
                crate::log::error(&format!("settings: cannot write {key}: {e}"));
                let l = i18n::gpui::localizer(cx);
                self.error =
                    Some(t!(l, "settings-error-write", reason = e.to_string()).into_owned());
                cx.notify();
            }
        }
    }

    /// The installed font families, read once from the text system.
    fn font_names(&mut self, cx: &mut Context<Self>) -> Rc<Vec<SharedString>> {
        if self.fonts.is_none() {
            let mut names = cx.text_system().all_font_names();
            names.sort_by_key(|n| n.to_lowercase());
            names.dedup();
            self.fonts = Some(Rc::new(names.into_iter().map(SharedString::from).collect()));
        }
        self.fonts.clone().expect("made above")
    }

    /// Copies a chosen theme file into the themes folder under a free name and
    /// reloads the themes, so its cards appear.
    fn import_theme(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.path.parent().map(|p| p.join("themes")) else {
            return;
        };
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(src) = paths.into_iter().next() else {
                return;
            };
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "theme".to_string());
            let mut dest = dir.join(format!("{stem}.json"));
            let mut n = 1;
            while dest.exists() {
                dest = dir.join(format!("{stem}-{n}.json"));
                n += 1;
            }
            let written =
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::copy(&src, &dest).map(|_| ()));
            match written {
                Err(e) => {
                    let reason = e.to_string();
                    this.update(cx, |v, cx| {
                        let l = i18n::gpui::localizer(cx);
                        v.error = Some(
                            t!(l, "settings-theme-import-error", reason = reason).into_owned(),
                        );
                        cx.notify();
                    })
                    .ok();
                }
                // Reload the themes now rather than waiting for the watcher,
                // outside this view's update (the reload repaints every window).
                Ok(()) => {
                    cx.update(|cx| host(cx).file_changed(cx, settings::ChangedFile::Theme(dest)))
                }
            }
        })
        .detach();
    }

    /// The Appearance page's live preview column: a miniature window drawn in
    /// the active theme's colours, above a caption naming theme, accent and
    /// density.
    fn preview_aside(&self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let m = AppearanceModel::from_settings(&self.settings(cx));
        let subtle = tokens.text_subtle;
        let accent_name = match m.accent {
            AccentPreset::Brand => t!(l, "settings-accent-brand"),
            AccentPreset::Ember => t!(l, "settings-accent-ember"),
            AccentPreset::Amber => t!(l, "settings-accent-amber"),
            AccentPreset::Coral => t!(l, "settings-accent-coral"),
            AccentPreset::Ink => t!(l, "settings-accent-ink"),
        }
        .into_owned();
        let density_name = match m.density {
            Density::Compact => t!(l, "settings-density-compact"),
            Density::Cozy => t!(l, "settings-density-cozy"),
        }
        .into_owned();
        let caption = t!(
            l,
            "settings-preview-caption",
            theme = cx.theme().name.to_string(),
            accent = accent_name,
            density = density_name
        )
        .into_owned();
        let sb_row = |label: SharedString, selected: bool, strong: bool| {
            div()
                .flex()
                .items_center()
                .mx(metrics::SPACE_2)
                .px(metrics::SPACE_3)
                .h(metrics::text_rows(
                    metrics::SPACE_7,
                    &[metrics::font_size_3xs()],
                ))
                .rounded(metrics::RADIUS_2XS)
                .text_size(metrics::font_size_3xs())
                .text_color(if strong {
                    tokens.sidebar_text_strong
                } else {
                    tokens.sidebar_muted
                })
                .when(selected, |d| d.bg(tokens.sidebar_active))
                .child(label)
        };
        let avatar = |initials: &'static str, fill: gpui::Hsla, text: gpui::Hsla| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(metrics::scaled_box(metrics::SPACE_6, themes::FontSize::Xs3))
                .rounded(metrics::RADIUS_FULL)
                .bg(fill)
                .text_size(metrics::font_size_3xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(text)
                .child(initials)
        };
        let message = |initials: &'static str, name: &'static str, body: String| {
            div()
                .flex()
                .items_start()
                .gap(metrics::SPACE_2)
                .child(avatar(initials, colors.element_selected, colors.text))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(metrics::font_size_3xs())
                                .font_weight(metrics::font_weight_bold())
                                .text_color(colors.text)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(metrics::font_size_3xs())
                                .text_color(colors.text_muted)
                                .child(body),
                        ),
                )
        };
        let sidebar = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_SETTINGS_PREVIEW_SIDEBAR)
            .gap(metrics::SPACE_1)
            .py(metrics::LAYOUT_SETTINGS_INSET)
            .bg(tokens.sidebar_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .px(metrics::SPACE_2)
                    .pb(metrics::SPACE_2)
                    .child(components::logo::logo(metrics::SPACE_6, cx))
                    .child(
                        div()
                            .text_size(metrics::font_size_3xs())
                            .font_weight(metrics::font_weight_bold())
                            .text_color(tokens.sidebar_text_strong)
                            .child("Parla"),
                    ),
            )
            .child(sb_row(
                SharedString::from(t!(l, "settings-preview-unreads").into_owned()),
                false,
                false,
            ))
            .child(sb_row(SharedString::from("# design"), true, true))
            .child(sb_row(SharedString::from("# eng"), false, true))
            .child(sb_row(SharedString::from("# random"), false, false));
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(metrics::SPACE_4)
            .p(metrics::SPACE_4)
            .bg(colors.background)
            .child(
                div()
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_bold())
                    .text_color(colors.text)
                    .child("# design"),
            )
            .child(message(
                "AT",
                "Aiko",
                t!(l, "settings-preview-message").into_owned(),
            ))
            .child(
                div()
                    .mx(-metrics::SPACE_4)
                    .px(metrics::SPACE_4)
                    .py(metrics::SPACE_1)
                    .bg(tokens.message_mention_background)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(metrics::SPACE_2)
                            .child(avatar("JW", colors.element_selected, colors.text))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(metrics::font_size_3xs())
                                            .font_weight(metrics::font_weight_bold())
                                            .text_color(colors.text)
                                            .child("Jonas"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(metrics::SPACE_1)
                                            .text_size(metrics::font_size_3xs())
                                            .text_color(colors.text_muted)
                                            .child(
                                                div()
                                                    .text_color(tokens.mention_text)
                                                    .child("@Marta"),
                                            )
                                            .child(t!(l, "settings-preview-mention").into_owned()),
                                    ),
                            ),
                    ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .h(metrics::LAYOUT_SETTINGS_SEARCH_HEIGHT)
                    .px(metrics::SPACE_1)
                    .rounded(metrics::RADIUS_SM)
                    .border_1()
                    .border_color(colors.border_strong)
                    .bg(colors.surface_background)
                    .child(
                        div()
                            .w(metrics::SPACE_7)
                            .h(metrics::SPACE_6)
                            .rounded(metrics::RADIUS_XS)
                            .bg(colors.element_background),
                    ),
            );
        let mini = div()
            .flex()
            .flex_none()
            .h(metrics::LAYOUT_SETTINGS_PREVIEW_WINDOW)
            .rounded(metrics::RADIUS_LG)
            .overflow_hidden()
            .border_1()
            .border_color(colors.border)
            .shadow(components::controls::shadow(
                components::controls::Shadow::Md,
            ))
            .bg(colors.background)
            .child(sidebar)
            .child(main);
        div()
            .debug_selector(|| "settings-appearance-preview".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_SETTINGS_PREVIEW)
            .gap(metrics::SPACE_4)
            .py(metrics::SPACE_8)
            .px(metrics::SPACE_6)
            .border_l_1()
            .border_color(colors.border)
            .bg(tokens.bg_sunken)
            .child(
                div()
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(subtle)
                    .child(t!(l, "settings-preview-title").to_uppercase()),
            )
            .child(mini)
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(caption),
            )
    }

    /// Picks `name` as the theme of its appearance. With a fixed mode of the
    /// other appearance the mode follows, so the pick shows at once.
    fn pick_theme(&mut self, name: &str, light: bool, cx: &mut Context<Self>) {
        let mode = self.settings(cx).theme.mode;
        self.apply(
            if light {
                AppearanceChange::ThemeLight(name.to_string())
            } else {
                AppearanceChange::ThemeDark(name.to_string())
            },
            cx,
        );
        let want = if light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        if mode != ThemeMode::System && mode != want {
            self.apply(AppearanceChange::ThemeMode(want), cx);
        }
    }

    /// The text inputs of the Notifications page, made on first use.
    fn inputs(
        &mut self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, Entity<TextInput>, Entity<TextInput>) {
        if self.inputs.is_none() {
            let keyword = cx.new(TextInput::new);
            let from = cx.new(TextInput::new);
            let to = cx.new(TextInput::new);
            let add = t!(l, "settings-keywords-add").into_owned();
            let from_name = t!(l, "settings-quiet-from-name").into_owned();
            let to_name = t!(l, "settings-quiet-to-name").into_owned();
            from.update(cx, |t, _| t.set_aria_label(from_name));
            to.update(cx, |t, _| t.set_aria_label(to_name));
            keyword.update(cx, |t, _| {
                t.set_single_line(true);
                t.set_placeholder(add);
            });
            let hhmm = t!(l, "settings-time-placeholder").into_owned();
            for input in [&from, &to] {
                let ph = hhmm.clone();
                input.update(cx, |t, _| {
                    t.set_single_line(true);
                    t.set_placeholder(ph);
                });
            }
            let subs = vec![
                cx.subscribe(&from, |v, _, _: &TextInputEvent, cx| v.time_typed(true, cx)),
                cx.subscribe(&to, |v, _, _: &TextInputEvent, cx| v.time_typed(false, cx)),
            ];
            self.inputs = Some(Inputs {
                keyword,
                from,
                to,
                _subs: subs,
            });
        }
        let i = self.inputs.as_ref().expect("made above");
        (i.keyword.clone(), i.from.clone(), i.to.clone())
    }

    /// A quiet-hours field changed: a valid time that differs from the stored
    /// one is written; anything else waits for more typing.
    fn time_typed(&mut self, from: bool, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else { return };
        let input = if from { &inputs.from } else { &inputs.to };
        let Some(time) = parse_time(input.read(cx).text()) else {
            return;
        };
        let Some(mut q) = self.settings(cx).notifications.quiet_hours else {
            return;
        };
        let slot = if from { &mut q.from } else { &mut q.to };
        if *slot != time {
            *slot = time;
            self.apply(NotificationsChange::QuietHours(Some(q)), cx);
        }
    }

    /// Adds the typed keyword (Enter in the keyword box).
    fn add_typed_keyword(&mut self, cx: &mut Context<Self>) {
        let Some(inputs) = &self.inputs else { return };
        let input = inputs.keyword.clone();
        let words = self.settings(cx).notifications.keywords;
        if let Some(next) = add_keyword(&words, input.read(cx).text()) {
            self.apply(NotificationsChange::Keywords(next), cx);
            input.update(cx, |t, cx| t.set_text("", cx));
        }
    }

    fn notifications(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let error = cx.theme().status().error;
        let m = NotificationsModel::from_settings(&self.settings(cx));
        let (keyword_input, from_input, to_input) = self.inputs(l, cx);

        let desktop_card = |this: &Self,
                            cx: &mut Context<Self>,
                            id: &'static str,
                            title: String,
                            desc: String,
                            value: DesktopNotifications| {
            let title = SharedString::from(title);
            let el = radio_card(id, title.clone(), desc, m.desktop == value, &colors, subtle)
                .a11y_radio(this.a11y, || title, m.desktop == value);
            this.wire(el, cx, move |v, _, cx| {
                v.apply(NotificationsChange::Desktop(value), cx)
            })
        };
        let desktop_body = div()
            .flex()
            .gap(metrics::SPACE_4)
            .child(desktop_card(
                self,
                cx,
                "settings-desktop-all",
                t!(l, "settings-desktop-all").into_owned(),
                t!(l, "settings-desktop-all-desc").into_owned(),
                DesktopNotifications::All,
            ))
            .child(desktop_card(
                self,
                cx,
                "settings-desktop-mentions",
                t!(l, "settings-desktop-mentions").into_owned(),
                t!(l, "settings-desktop-mentions-desc").into_owned(),
                DesktopNotifications::Mentions,
            ))
            .child(desktop_card(
                self,
                cx,
                "settings-desktop-none",
                t!(l, "settings-desktop-none").into_owned(),
                t!(l, "settings-desktop-none-desc").into_owned(),
                DesktopNotifications::None,
            ));

        let preview = self.wire(
            switch(
                "settings-preview",
                m.show_preview,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-preview-label").into_owned(),
                m.show_preview,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).notifications.show_preview;
                v.apply(NotificationsChange::ShowPreview(on), cx)
            },
        );
        let desktop_body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(desktop_body)
            .child(settings_row(
                t!(l, "settings-preview-label").into_owned(),
                Some(t!(l, "settings-preview-help").into_owned().into()),
                preview,
                &colors,
                subtle,
            ));

        let mut chips = Vec::new();
        for (i, word) in m.keywords.iter().enumerate() {
            let el = keyword_chip(
                format!("settings-keyword-{i}"),
                word,
                &colors,
                tokens.accent_soft_text,
            )
            .when(self.a11y, |el| {
                let name = t!(l, "settings-keywords-remove", word = word.clone());
                el.a11y_button(true, || name.into_owned())
            });
            chips.push(self.wire(el, cx, move |v, _, cx| {
                let mut words = v.settings(cx).notifications.keywords;
                if i < words.len() {
                    words.remove(i);
                    v.apply(NotificationsChange::Keywords(words), cx);
                }
            }));
        }
        let keyword_focused = keyword_input.read(cx).focus_handle(cx).is_focused(window);
        let keywords_body = keyword_field(
            chips,
            keyword_input,
            keyword_focused,
            &colors,
            tokens.border_control,
        )
        .on_key_down(cx.listener(|v, ev: &KeyDownEvent, _, cx| {
            if ev.keystroke.key == "enter" {
                v.add_typed_keyword(cx);
                cx.stop_propagation();
            }
        }));

        let sound_body = self.sound_tiles(l, cx);
        let overrides_body = self.overrides_table(window, l, cx);

        let quiet = self.wire(
            switch(
                "settings-quiet",
                m.quiet_hours.is_some(),
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-quiet-title").into_owned(),
                m.quiet_hours.is_some(),
            ),
            cx,
            |v, _, cx| {
                let next = match v.settings(cx).notifications.quiet_hours {
                    Some(_) => None,
                    None => Some(QuietHours {
                        from: QUIET_FROM.into(),
                        to: QUIET_TO.into(),
                        days: Vec::new(),
                    }),
                };
                v.apply(NotificationsChange::QuietHours(next), cx)
            },
        );
        let mut quiet_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_6)
            .child(quiet);
        if let Some(q) = &m.quiet_hours {
            // The fields follow the stored times unless the user is typing.
            for (input, stored) in [(&from_input, &q.from), (&to_input, &q.to)] {
                let typing = input.focus_handle(cx).is_focused(window);
                if !typing && input.read(cx).text() != stored {
                    let stored = stored.clone();
                    input.update(cx, |t, cx| t.set_text(&stored, cx));
                }
            }
            let bad = |input: &Entity<TextInput>, cx: &App| {
                let text = input.read(cx).text();
                !(text.is_empty() || parse_time(text).is_some())
            };
            let border_for = |bad: bool| if bad { error } else { tokens.border_control };
            let (from_bad, to_bad) = (bad(&from_input, cx), bad(&to_input, cx));
            let (from_focused, to_focused) = (
                from_input.focus_handle(cx).is_focused(window),
                to_input.focus_handle(cx).is_focused(window),
            );
            let label = |text: String| {
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(text)
            };
            // An invalid time also says so in words and an icon, not colour alone.
            let hint = |id: &'static str, bad: bool| {
                bad.then(|| {
                    div()
                        .debug_selector(|| id.to_string())
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text)
                        .child(
                            components::icon::Icon::new(components::icon::IconName::Alert)
                                .size(metrics::ICON_SIZE_SM)
                                .color(error),
                        )
                        .child(t!(l, "settings-time-invalid").into_owned())
                })
            };
            quiet_row = quiet_row
                .child(label(t!(l, "settings-quiet-from").into_owned()))
                .child(time_field(
                    "settings-quiet-from",
                    from_input,
                    from_focused,
                    &colors,
                    border_for(from_bad),
                    components::live_settings::code_font(cx),
                ))
                .children(hint("settings-quiet-from-hint", from_bad))
                .child(label(t!(l, "settings-quiet-to").into_owned()))
                .child(time_field(
                    "settings-quiet-to",
                    to_input,
                    to_focused,
                    &colors,
                    border_for(to_bad),
                    components::live_settings::code_font(cx),
                ))
                .children(hint("settings-quiet-to-hint", to_bad));
        }
        // The days a window starts on, inline after the times: all lit when
        // none are picked. One tight group, 4 pt apart, so the seven tiles
        // stay on one line.
        if let Some(q) = &m.quiet_hours {
            let mut days = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_2);
            for (day, id, letter, name) in QUIET_DAYS {
                let on = q.days.is_empty() || q.days.contains(&day);
                let el = components::settings_controls::day_tile(
                    id,
                    l.format("parla", letter, None).into_owned(),
                    l.format("parla", name, None).into_owned(),
                    on,
                    &colors,
                );
                days = days.child(self.wire(el, cx, move |v, _, cx| {
                    let Some(mut q) = v.settings(cx).notifications.quiet_hours else {
                        return;
                    };
                    let next = toggle_day(&q.days, day);
                    if next != q.days {
                        q.days = next;
                        v.apply(NotificationsChange::QuietHours(Some(q)), cx);
                    }
                }));
            }
            quiet_row = quiet_row.child(days);
        }

        let ring = self.wire(
            switch(
                "settings-live-call-ring",
                m.live_call_ring,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-live-calls-ring").into_owned(),
                m.live_call_ring,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).calls.ring;
                v.apply(NotificationsChange::LiveCallRing(on), cx)
            },
        );
        // The board's row: the switch, its label, then the ringtone pill.
        let ringtone = self.settings(cx).calls.ringtone;
        let shown_id =
            sound_picker::effective(&ringtone, sounds::ringtones(), sounds::DEFAULT_RINGTONE);
        let shown = if shown_id == sounds::NONE {
            t!(l, "settings-calls-ringtone-none").into_owned()
        } else {
            sounds::find(shown_id)
                .map(|s| l.format("parla", s.name_key, None).into_owned())
                .unwrap_or_default()
        };
        let open = self.ringtone_open;
        let trigger = self.wire(
            select_trigger("settings-live-calls-ringtone", shown.clone(), open, &colors)
                .a11y_select(
                    self.a11y,
                    || t!(l, "settings-calls-ringtone").into_owned(),
                    || shown,
                    open,
                ),
            cx,
            |v, _, cx| {
                v.ringtone_open = !v.ringtone_open;
                cx.notify();
            },
        );
        let options = open.then(|| {
            let mut options = Vec::with_capacity(sounds::ringtones().len() + 1);
            let choices = sounds::ringtones()
                .iter()
                .map(|s| (s.id, l.format("parla", s.name_key, None).into_owned()))
                .chain([(
                    sounds::NONE,
                    t!(l, "settings-calls-ringtone-none").into_owned(),
                )]);
            for (value, label) in choices {
                let el = select_option(
                    format!("settings-live-calls-ringtone-{value}"),
                    label.clone(),
                    shown_id == value,
                    &colors,
                )
                .when(self.a11y, |el| {
                    el.a11y_option(true, || label.clone(), shown_id == value)
                });
                options.push(self.wire(el, cx, move |v, _, cx| {
                    v.apply(CallsChange::Ringtone(value.into()), cx)
                }));
            }
            options
        });
        let this = cx.entity();
        let picker = select(
            "settings-live-calls-ringtone",
            trigger,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |v, cx| {
                    v.ringtone_open = false;
                    cx.notify();
                })
            },
            window,
            cx,
        );
        let live_calls_body = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .min_h(metrics::layout_row_cozy())
            .child(ring)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(t!(l, "settings-live-calls-ring").into_owned()),
            )
            .child(picker);

        div()
            .flex()
            .flex_col()
            .child(Self::page_header(
                t!(l, "settings-notifications-title").into_owned(),
                Some(t!(l, "settings-notifications-subtitle").into_owned()),
                &colors,
            ))
            .child(div().h(metrics::SPACE_4))
            .child(Self::section(
                l,
                "settings-desktop-title",
                "settings-desktop-desc",
                desktop_body,
                true,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-keywords-title",
                "settings-keywords-desc",
                keywords_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-sound-title",
                "settings-sound-desc",
                sound_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-quiet-title",
                "settings-quiet-desc",
                quiet_row,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-overrides-title",
                "settings-overrides-desc",
                overrides_body,
                false,
                cx,
            ))
            .child(Self::section(
                l,
                "settings-live-calls-title",
                "settings-live-calls-desc",
                live_calls_body,
                false,
                cx,
            ))
            .pb(metrics::SPACE_8)
    }
}

/// The value after `current` on `ladder` (`up`) or before it, staying at the
/// ends. A value between steps moves to the next step its way.
pub fn step(ladder: &[u32], current: u32, up: bool) -> u32 {
    let next = if up {
        ladder.iter().copied().find(|&v| v > current)
    } else {
        ladder.iter().rev().copied().find(|&v| v < current)
    };
    next.unwrap_or(current)
}

/// A callback that updates `view` and notifies it, like `Context::observe`.
fn notify_view(view: gpui::WeakEntity<SettingsView>) -> OnChange {
    Rc::new(move |cx| {
        let _ = view.update(cx, |_, cx| cx.notify());
    })
}

/// The signed-in workspaces, in the manager's order (none without one).
fn accounts(cx: &App) -> Vec<AccountRow> {
    host(cx).accounts(cx)
}

impl SettingsView {
    /// Asks `title` in this window with Cancel (the default) and `confirm`;
    /// runs `then` only on `confirm`. `danger` fills the confirm button in the
    /// danger colour, for a step that cannot be undone.
    #[allow(clippy::too_many_arguments)]
    fn confirm(
        &mut self,
        title: String,
        detail: String,
        confirm: String,
        danger: bool,
        icon: Option<components::icon::IconName>,
        extras: app_confirm::Extras,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        app_confirm::open(
            self,
            title,
            detail,
            confirm,
            danger,
            icon,
            extras,
            window,
            cx,
            move |this, _ticked, window, cx| then(this, window, cx),
        );
    }

    /// A number between `-` and `+` that steps `ladder`; `read` is the key's
    /// live value and `make` the edit for a new one.
    #[allow(clippy::too_many_arguments)]
    fn stepper_control<C: SettingChange + 'static>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        value: u32,
        unit: String,
        names: (String, String),
        ladder: &'static [u32],
        read: fn(&Settings) -> u32,
        make: fn(u32) -> C,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let (subtle, sunken) = (tokens.text_subtle, tokens.bg_sunken);
        let (dec_name, inc_name) = names;
        let end = |this: &Self, cx: &mut Context<Self>, up: bool, name: String| {
            let (suffix, label) = if up {
                ("inc", "+")
            } else {
                ("dec", "\u{2212}")
            };
            // At the end of the ladder the button is muted and does nothing.
            let enabled = step(ladder, value, up) != value;
            let el = stepper_button(format!("{id}-{suffix}"), label, name, enabled, &colors);
            if !enabled {
                return el;
            }
            this.wire(el, cx, move |v, _, cx| {
                let now = read(&v.settings(cx));
                let next = step(ladder, now, up);
                if next != now {
                    v.apply(make(next), cx);
                }
            })
        };
        let dec = end(self, cx, false, dec_name);
        let inc = end(self, cx, true, inc_name);
        let font = components::live_settings::code_font(cx);
        stepper(
            dec,
            value.to_string(),
            unit,
            inc,
            &colors,
            subtle,
            sunken,
            font,
        )
    }

    /// A button for an action that cannot be undone: filled in the danger
    /// colour with its text colour (board `btn-danger btn-sm`).
    fn danger_button(
        &self,
        id: &'static str,
        label: String,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme().clone();
        let el = components::controls::danger_button_small(id, label, true, &theme)
            .debug_selector(|| id.to_string());
        self.wire(el, cx, f)
    }

    /// Delete all data, after the same "Remove all local data?" dialog as
    /// `app::DeleteAllData`; the app then quits.
    fn delete_all_button(
        &self,
        id: &'static str,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        self.danger_button(
            id,
            t!(l, "settings-danger-delete-button").into_owned(),
            cx,
            |v, window, cx| {
                let l = i18n::gpui::localizer(cx);
                app_confirm::open(
                    v,
                    t!(l, "shell-delete-all-title").into_owned(),
                    String::new(),
                    t!(l, "shell-delete-all-confirm").into_owned(),
                    true,
                    Some(components::icon::IconName::Refresh),
                    host(cx).delete_all_extras(&l, cx),
                    window,
                    cx,
                    |_, ticked, _, cx| {
                        host(cx).delete_all_now(ticked, cx);
                    },
                );
            },
        )
    }
}

/// A theme name as an id fragment: lowercase letters and digits, the rest `-`.
fn slug(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// The settings folder for the footer, with the home folder as `~`.
fn config_dir_text(file: &Path) -> String {
    let dir = file.parent().unwrap_or(file);
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = dir.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    dir.display().to_string()
}

impl app_confirm::ConfirmHost for SettingsView {
    fn confirm_slot(&mut self) -> &mut Option<ConfirmPane<Self>> {
        &mut self.app_confirm
    }

    fn focus_after_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.focus.clone() {
            window.focus(&focus, cx);
        }
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.lock_sub.is_none() {
            let on = self
                .lock_on
                .get_or_insert_with(|| notify_view(cx.entity().downgrade()))
                .clone();
            self.lock_sub = host(cx).observe_idle_lock(cx, on);
        }
        self.a11y = window.is_a11y_active();
        // The Advanced page's readout runs only while that page is on screen.
        self.sync_readout(window, cx);
        if host(cx).idle_locked(cx) {
            let focus = self
                .lock_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            // The page's own focus comes back after unlock.
            self.focused = false;
            return host(cx)
                .idle_cover(&focus, window, cx)
                .unwrap_or_else(div)
                .into_any_element();
        }
        if !self.focused {
            // One focus target for the window so Tab starts at the first control.
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            self.focus = Some(focus);
            self.focused = true;
        }
        if self.workspaces_watch.is_none() {
            let on = self
                .workspaces_on
                .get_or_insert_with(|| {
                    let view = cx.entity().downgrade();
                    Rc::new(move |signal, cx| {
                        let _ = view.update(cx, |v, cx| {
                            // A level or sound set from a conversation's bell
                            // shows in the Notifications page's overrides table.
                            if signal != WorkspaceSignal::NotifyPrefs
                                || v.page == Page::Notifications
                            {
                                cx.notify();
                            }
                        });
                    })
                })
                .clone();
            self.workspaces_watch = host(cx).watch_workspaces(cx, on);
        }
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let editor = (self.page == Page::Appearance && self.theme_editor.is_some())
            .then(|| self.theme_editor_page(window, &l, cx));
        // The plugin store fills the content pane like the theme editor: its
        // category column runs full height, so it skips the page padding.
        let store = (self.page == Page::Plugins && self.plugin_browser.is_some())
            .then(|| self.plugin_browser_page(window, &l, cx));
        let page = match self.page {
            _ if editor.is_some() || store.is_some() => div(),
            Page::General => self.general(window, &l, cx),
            Page::Appearance => self.appearance(window, &l, cx),
            Page::Notifications => self.notifications(window, &l, cx),
            Page::Keymap => self.keymap_page(window, &l, cx),
            Page::Workspaces | Page::Privacy => self.accounts_page(&l, cx),
            Page::Calls => self.calls_page(window, &l, cx),
            Page::Mcp => self.mcp_page(&l, cx),
            Page::Plugins => self.plugins_page(window, &l, cx),
            Page::Ai => self.ai_page(window, &l, cx),
            Page::Advanced => self.advanced_page(&l, cx),
        };
        let header = self.header(window, &l, cx);
        let nav = self.nav(&l, cx);
        if Self::store_error(cx).is_some() {
            self.pending.clear();
        }
        let notice = self.notice_text(cx).map(|message| {
            notice(
                "settings-error",
                message,
                themes::parla_tokens(cx.theme()).danger_soft,
                &colors,
            )
        });
        let page = div().flex().flex_col().children(notice).child(page);
        let mut page_column = div().flex().flex_col().flex_1().min_w_0().min_h_0().child(
            div()
                .id("settings-page")
                .debug_selector(|| "settings-page".into())
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scroll()
                .px(metrics::SPACE_9)
                .pt(metrics::SPACE_8)
                .child(page),
        );
        if self.page == Page::Appearance && editor.is_none() {
            page_column = page_column.child(self.appearance_footer(&l, cx));
        }
        let content = if let Some(store) = store {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.notice_text(cx).map(|message| {
                    components::settings_controls::notice(
                        "settings-error",
                        message,
                        themes::parla_tokens(cx.theme()).danger_soft,
                        &colors,
                    )
                }))
                .child(store)
        } else if let Some(editor) = editor {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(self.notice_text(cx).map(|message| {
                    components::settings_controls::notice(
                        "settings-error",
                        message,
                        themes::parla_tokens(cx.theme()).danger_soft,
                        &colors,
                    )
                }))
                .child(editor)
        } else if self.page == Page::Appearance {
            let preview = self.preview_aside(&l, cx);
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(page_column)
                .child(preview)
        } else {
            div().flex().flex_1().min_w_0().min_h_0().child(page_column)
        };
        let ui_font = components::live_settings::ui_font(cx);
        div()
            .id("settings-window")
            .when_some(self.focus.as_ref(), |d, f| d.track_focus(f))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .font_family(ui_font.0)
            .text_size(ui_font.1)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                // Cmd-F on macOS (where Ctrl-F moves the caret), Ctrl-F elsewhere.
                let m = &ev.keystroke.modifiers;
                let primary = if cfg!(target_os = "macos") {
                    m.platform && !m.control
                } else {
                    m.control && !m.platform
                };
                let cmd_f = primary && !m.alt && !m.shift && ev.keystroke.key == "f";
                if cmd_f {
                    if let Some(input) = this.search.clone() {
                        let focus = input.read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                if ev.keystroke.key == "tab" {
                    if ev.keystroke.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(nav).child(content))
            .children(
                self.app_confirm
                    .as_ref()
                    .map(|pane| app_confirm::render(pane, cx)),
            )
            .children(
                self.plugin_install
                    .as_ref()
                    .map(|pane| gif_page::render_install(pane, cx)),
            )
            .idle_input()
            .into_any_element()
    }
}

/// Mouse down and scroll in this window count as input where the OS has no
/// idle clock; macOS counts every input itself, so there it adds nothing.
trait IdleInput: gpui::InteractiveElement + Sized {
    fn idle_input(self) -> Self {
        if cfg!(target_os = "macos") {
            self
        } else {
            self.capture_any_mouse_down(|_, _, cx| host(cx).note_input(cx))
                .on_scroll(|_, _, cx| host(cx).note_input(cx))
        }
    }
}

impl<E: gpui::InteractiveElement> IdleInput for E {}

/// The open Settings window, so a second open focuses it.
struct OpenWindow(WindowHandle<SettingsView>);

impl Global for OpenWindow {}

/// The Settings window was asked for and is still opening: another request
/// meanwhile opens no second window.
struct OpeningWindow;

impl Global for OpeningWindow {}

/// Opens the Settings window on `settings_file`, or focuses the one already open.
pub fn open_at(cx: &mut App, settings_file: PathBuf, version: &str) {
    open_window(cx, settings_file, version, None);
}

/// [`open_at`] showing `page` (the open window switches to it).
pub fn open_on(cx: &mut App, settings_file: PathBuf, version: &str, page: Page) {
    open_window(cx, settings_file, version, Some(page));
}

fn open_window(cx: &mut App, settings_file: PathBuf, version: &str, page: Option<Page>) {
    if let Some(OpenWindow(handle)) = cx.try_global::<OpenWindow>() {
        let handle = *handle;
        let shown = handle.update(cx, |v, window, cx| {
            if let Some(page) = page {
                v.select_page(page, cx);
            }
            window.activate_window();
        });
        if shown.is_ok() {
            cx.activate(true);
            return;
        }
    }
    let bounds = Bounds::centered(
        None,
        size(
            metrics::LAYOUT_WINDOW_SETTINGS_WIDTH,
            metrics::LAYOUT_WINDOW_SETTINGS_HEIGHT,
        ),
        cx,
    );
    let version = version.to_string();
    if cx.has_global::<OpeningWindow>() {
        return;
    }
    cx.set_global(OpeningWindow);
    components::open_window::open_then(
        cx,
        window_options::settings(bounds),
        move |_, cx| {
            cx.new(|_| match page {
                Some(page) => view_on(settings_file, version, page),
                None => view(settings_file, version),
            })
        },
        |opened, cx| {
            cx.remove_global::<OpeningWindow>();
            if let Some(handle) = opened {
                cx.set_global(OpenWindow(handle));
                cx.activate(true);
            }
        },
    );
}
