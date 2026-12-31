use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Identifier of a chat provider (for example `fake`), as registered by the app.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct ProviderId(pub String);

/// Provider-side workspace identifier. Unique only within its provider.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct WorkspaceId(pub String);

/// Globally unique workspace key, text form `<provider>/<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WorkspaceKey {
    pub provider: ProviderId,
    pub id: WorkspaceId,
}

impl WorkspaceKey {
    pub fn new(provider: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            provider: ProviderId(provider.into()),
            id: WorkspaceId(id.into()),
        }
    }

    /// The `(provider, id)` path components for per-workspace files: `/` and
    /// `\` become `_`, and `.` or `..` become `_`, so neither can leave the
    /// directory they are joined to.
    pub fn path_parts(&self) -> (String, String) {
        fn safe(s: &str) -> String {
            let s: String = s
                .chars()
                .map(|c| if matches!(c, '/' | '\\') { '_' } else { c })
                .collect();
            if s == ".." || s == "." { "_".into() } else { s }
        }
        (safe(&self.provider.0), safe(&self.id.0))
    }

    /// The name of the account's sign-in in the OS keychain, the same for every
    /// provider: one item per account, `parla://account/<provider>/<id>`.
    pub fn keychain_url(&self) -> String {
        format!("parla://account/{}/{}", self.provider.0, self.id.0)
    }
}

impl std::fmt::Display for WorkspaceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.provider.0, self.id.0)
    }
}

impl std::str::FromStr for WorkspaceKey {
    type Err = String;

    /// Parses `<provider>/<id>`; both parts must be non-empty and the provider
    /// must not contain `/`. The id may not contain path separators.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.split_once('/') {
            Some((provider, id))
                if !provider.is_empty() && !id.is_empty() && !id.contains(['/', '\\']) =>
            {
                Ok(Self::new(provider, id))
            }
            _ => Err(format!("workspace key {text:?} is not <provider>/<id>")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ThemeSelection {
    pub mode: ThemeMode,
    pub light: String,
    pub dark: String,
}

/// Name of the built-in light theme.
pub const DEFAULT_LIGHT_THEME: &str = "Parla Light";
/// Name of the built-in dark theme.
pub const DEFAULT_DARK_THEME: &str = "Parla Dark";

impl Default for ThemeSelection {
    fn default() -> Self {
        Self {
            mode: ThemeMode::System,
            light: DEFAULT_LIGHT_THEME.into(),
            dark: DEFAULT_DARK_THEME.into(),
        }
    }
}

/// Global accent colour preset (Appearance page); `brand` keeps the theme's own accent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccentPreset {
    #[default]
    Brand,
    Ember,
    Amber,
    Coral,
    Ink,
}

impl AccentPreset {
    /// Every preset, in the order the Appearance page lists them.
    pub const ALL: [AccentPreset; 5] = [
        AccentPreset::Brand,
        AccentPreset::Ember,
        AccentPreset::Amber,
        AccentPreset::Coral,
        AccentPreset::Ink,
    ];

    /// The `snake_case` name used in the settings file and in ids.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Brand => "brand",
            Self::Ember => "ember",
            Self::Amber => "amber",
            Self::Coral => "coral",
            Self::Ink => "ink",
        }
    }
}

/// Which icon Parla shows: the Dock and app switcher (macOS), the title bar and
/// taskbar of its windows (Windows), the icon of windows opened afterwards
/// (Linux X11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AppIconStyle {
    /// The icon that follows the system light or dark appearance.
    #[default]
    Auto,
    /// The light icon.
    Light,
    /// The dark icon.
    Dark,
    /// The logo in the colours of the active theme.
    Themed,
}

impl AppIconStyle {
    /// Every style, in the order the Appearance page lists them.
    pub const ALL: [AppIconStyle; 4] = [
        AppIconStyle::Auto,
        AppIconStyle::Light,
        AppIconStyle::Dark,
        AppIconStyle::Themed,
    ];

    /// The `snake_case` name used in the settings file and in ids.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Themed => "themed",
        }
    }
}

/// Which key sends from the composer. Shift-Enter always inserts a newline; a
/// plain Enter does when Cmd-Enter sends, and Cmd-Enter does nothing when Enter sends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SendKey {
    /// Enter sends; Shift-Enter makes a newline.
    #[default]
    Enter,
    /// Cmd-Enter (Ctrl-Enter off macOS) sends; Enter makes a newline.
    CmdEnter,
}

/// Whether motion is reduced: GIF and animated emoji autoplay, animations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReduceMotion {
    /// Follow the operating system's setting.
    #[default]
    System,
    /// Always reduce motion.
    On,
    /// Never reduce motion, whatever the system says.
    Off,
}

impl ReduceMotion {
    /// Whether motion is reduced, given what the operating system asks.
    pub fn resolve(self, os_reduces: bool) -> bool {
        match self {
            Self::System => os_reduces,
            Self::On => true,
            Self::Off => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    Cozy,
}

/// When the Dock icon shows (macOS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DockIcon {
    /// Always, even while the window is closed and only the menu-bar icon is left.
    #[default]
    Always,
    /// Only while a window is open (needs the `tray` icon to get back in).
    WithWindow,
    /// Never: menu bar only (needs the `tray` icon; without it the Dock icon stays).
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidebarSort {
    Alphabetical,
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SidebarSettings {
    pub show_unreads_section: bool,
    pub sort: SidebarSort,
    /// The user's own sidebar sections, in order. The app keeps them in the
    /// workspace's file (`workspaces/<provider>/<id>.json`), as conversation
    /// ids are per workspace. Local to Parla, except for a provider that keeps
    /// its own sections: those sync both ways (`CustomSection::remote`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<CustomSection>,
    /// Provider ids of linked sections deleted here whose delete the provider
    /// has not accepted yet (offline): kept so the delete is replayed on the
    /// next connect and the section is not brought back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deleted_sections: Vec<String>,
    /// The id the next new section takes at least: past every id ever given
    /// to one of this workspace's sections, so an id is never reused (a
    /// provider call about a deleted section may still name it). The app
    /// keeps it in the workspace's file; 0 (unset) is written as nothing.
    #[serde(skip_serializing_if = "is_zero")]
    pub next_section_id: u32,
}

impl Default for SidebarSettings {
    fn default() -> Self {
        Self {
            show_unreads_section: true,
            sort: SidebarSort::Alphabetical,
            sections: Vec::new(),
            deleted_sections: Vec::new(),
            next_section_id: 0,
        }
    }
}

/// One of the user's own sidebar sections: a name and the conversations it
/// holds (provider conversation ids). Listed above Channels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CustomSection {
    /// Stable within the workspace; the folded state is kept under it.
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub conversations: Vec<String>,
    /// The provider's id of the section this one is linked to, set by the app
    /// when the provider keeps sections too (`sidebar_sections`); absent for a
    /// section that exists only here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// A section edited here (name, place or conversations) whose provider
    /// call has not succeeded yet: the provider's changes to it are ignored
    /// and on the next connect it gets this section's state instead of
    /// overwriting it. Cleared only by a send that saw the latest `edit_gen`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dirty: bool,
    /// Counts the edits made here to this section (renames, moves, added or
    /// removed conversations, its creation), wrapping. A send clears `dirty`
    /// only when no edit was made since it started.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub edit_gen: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Clock {
    #[serde(rename = "24h")]
    H24,
    #[serde(rename = "12h")]
    H12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InlineImages {
    Always,
    OnClick,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct MessageSettings {
    pub show_avatars: bool,
    pub clock: Clock,
    pub inline_images: InlineImages,
}

impl Default for MessageSettings {
    fn default() -> Self {
        Self {
            show_avatars: true,
            clock: Clock::H24,
            inline_images: InlineImages::OnClick,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DesktopNotifications {
    All,
    Mentions,
    None,
}

/// A day of the week, spelled `mon` .. `sun` in the file.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
        Weekday::Sat,
        Weekday::Sun,
    ];
}

/// Local-time window, `HH:MM` each. It may wrap midnight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QuietHours {
    pub from: String,
    pub to: String,
    /// Days the window starts on (a window that wraps midnight belongs to the
    /// day it starts). Empty: every day.
    #[serde(default)]
    pub days: Vec<Weekday>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NotificationSettings {
    pub desktop: DesktopNotifications,
    pub keywords: Vec<String>,
    /// The sound of a message in a channel (`none` for silence).
    pub sound: String,
    /// The sound of a message that mentions you or arrives in a direct or
    /// group conversation (`none` for silence).
    pub mention_sound: String,
    pub quiet_hours: Option<QuietHours>,
    /// Show the message text in a notification. Off: only the sender and the
    /// channel.
    pub show_preview: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            desktop: DesktopNotifications::Mentions,
            keywords: Vec::new(),
            sound: "subtle".into(),
            mention_sound: "subtle".into(),
            quiet_hours: None,
            show_preview: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PerformanceSettings {
    pub image_cache_mb: u32,
    pub message_window: u32,
    pub lean_after_minutes: u32,
}

impl Default for PerformanceSettings {
    fn default() -> Self {
        Self {
            image_cache_mb: 32,
            message_window: 200,
            lean_after_minutes: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SendLaterSettings {
    pub presets: Vec<String>,
    /// IANA zone name overriding the profile zone for scheduling.
    pub timezone: Option<String>,
}

impl Default for SendLaterSettings {
    fn default() -> Self {
        Self {
            presets: vec!["tomorrow 09:00".into(), "monday 09:00".into()],
            timezone: None,
        }
    }
}

/// The Lock store when idle choices the Settings page offers, in minutes
/// (`0` is off). The file accepts any number.
pub const LOCK_AFTER_STEPS: &[u32] = &[0, 5, 15, 30, 60];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct StorageSettings {
    pub cache_mb: u32,
    pub retention_days: u32,
    /// Minutes without input after which Parla closes the encrypted store,
    /// forgets the store keys it holds in memory and shows a lock screen;
    /// `0` is off. Applies at once.
    pub lock_after_minutes: u32,
}

impl Default for StorageSettings {
    fn default() -> Self {
        Self {
            cache_mb: 8,
            retention_days: 90,
            lock_after_minutes: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GifSendAs {
    Link,
    Upload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GifAutoplay {
    Visible,
    Hover,
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct GifSettings {
    pub providers: Vec<String>,
    pub rating: String,
    pub send_as: GifSendAs,
    pub folder: Option<String>,
    pub autoplay_in_messages: GifAutoplay,
}

impl Default for GifSettings {
    fn default() -> Self {
        Self {
            providers: vec!["giphy".into(), "klipy".into(), "my-gifs".into()],
            rating: "pg-13".into(),
            send_as: GifSendAs::Upload,
            folder: None,
            autoplay_in_messages: GifAutoplay::Visible,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JoinWith {
    Native,
    Window,
    Browser,
    ProviderApp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct CallSettings {
    pub ring: bool,
    pub ringtone: String,
    pub join_with: JoinWith,
    pub mute_on_join: bool,
    pub camera_on_join: bool,
    /// Microphone for native calls, by name; `None` follows the system
    /// default. A named device that is not connected falls back to the
    /// default until it is.
    pub input_device: Option<String>,
    /// Speaker for native calls, by name; `None` follows the system default.
    pub output_device: Option<String>,
    /// Camera for native calls and the Settings preview, by name; `None`
    /// follows the system default. A named camera that is not connected
    /// falls back to the default.
    pub camera: Option<String>,
    /// Linux: use Cisco's OpenH264 for call video, downloaded from Cisco on
    /// first start (never bundled). Off makes native calls audio only on
    /// this computer. Other platforms use their system codec and ignore it.
    pub openh264: bool,
    /// macOS: a running call has its own icon in the Dock. Other platforms
    /// ignore it.
    pub dock_icon: bool,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self {
            ring: true,
            ringtone: "parla-chime".into(),
            join_with: JoinWith::Native,
            mute_on_join: true,
            camera_on_join: false,
            input_device: None,
            output_device: None,
            camera: None,
            openh264: true,
            dock_icon: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UpdateSettings {
    pub check: bool,
    /// A release tag the user chose to skip; a newer version is still offered.
    pub skip: Option<String>,
    /// Which releases to offer: stable ones only, or also the beta builds.
    pub channel: UpdateChannel,
}

/// The release channel the updater follows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// Stable releases only.
    #[default]
    Stable,
    /// Also the prereleases built on every merge to main.
    Beta,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            check: true,
            skip: None,
            channel: UpdateChannel::Stable,
        }
    }
}

/// Per-workspace MCP policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct McpWorkspaceSettings {
    /// Whether MCP clients may see this workspace at all (off by default).
    pub enabled: bool,
    pub allow_writes: bool,
    pub confirm_writes: bool,
    pub include_dms: bool,
    pub allow_channels: Vec<String>,
    pub deny_channels: Vec<String>,
}

impl Default for McpWorkspaceSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_writes: false,
            confirm_writes: true,
            include_dms: false,
            allow_channels: Vec::new(),
            deny_channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct McpSettings {
    pub enabled: bool,
    /// Days the MCP audit log keeps rows before they are pruned.
    pub audit_retention_days: u32,
    /// Keyed by workspace key, `<provider>/<id>`.
    pub workspaces: BTreeMap<String, McpWorkspaceSettings>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            audit_retention_days: 90,
            workspaces: BTreeMap::new(),
        }
    }
}

impl McpSettings {
    /// The policy for `key`: its entry, or the default (disabled) when the
    /// workspace has none. Entries whose key is not a valid workspace key never
    /// match (they are reported when the file loads).
    pub fn workspace(&self, key: &WorkspaceKey) -> McpWorkspaceSettings {
        self.workspaces
            .get(&key.to_string())
            .cloned()
            .unwrap_or_default()
    }
}

/// The model server the AI features talk to: one on this computer (or a
/// server the user runs), or a company's cloud API the user opted in to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum AiProvider {
    /// Ollama, at its server root.
    #[default]
    #[serde(rename = "ollama")]
    Ollama,
    /// LM Studio's OpenAI-compatible server.
    #[serde(rename = "lmstudio")]
    LmStudio,
    /// Any server speaking the OpenAI-compatible API, at the URL the user
    /// types (with its version path, e.g. `/v1`).
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
    /// Anthropic's cloud API, at its official host only. Sends messages to
    /// Anthropic; selectable only after the user consents (`cloud_consent`).
    #[serde(rename = "anthropic")]
    Anthropic,
    /// OpenAI's cloud API, at its official host only; after consent.
    #[serde(rename = "openai")]
    OpenAi,
    /// Google's Gemini API, at its official host only; after consent.
    #[serde(rename = "google")]
    Google,
}

impl AiProvider {
    pub const ALL: [AiProvider; 6] = [
        AiProvider::Ollama,
        AiProvider::LmStudio,
        AiProvider::OpenAiCompatible,
        AiProvider::Anthropic,
        AiProvider::OpenAi,
        AiProvider::Google,
    ];

    /// The settings value (`"ollama"`, `"anthropic"`, ...), as
    /// `cloud_consent` lists it.
    pub fn id(self) -> &'static str {
        match self {
            AiProvider::Ollama => "ollama",
            AiProvider::LmStudio => "lmstudio",
            AiProvider::OpenAiCompatible => "openai_compatible",
            AiProvider::Anthropic => "anthropic",
            AiProvider::OpenAi => "openai",
            AiProvider::Google => "google",
        }
    }

    /// Whether the provider is a company's cloud API: messages leave the
    /// computer for that company, so it needs the user's consent.
    pub fn is_cloud(self) -> bool {
        matches!(
            self,
            AiProvider::Anthropic | AiProvider::OpenAi | AiProvider::Google
        )
    }

    /// Where the provider listens: this machine for a local server, the
    /// official host (fixed, never edited) for a cloud API.
    pub fn default_endpoint(self) -> &'static str {
        match self {
            AiProvider::Ollama => "http://localhost:11434",
            AiProvider::LmStudio => "http://localhost:1234/v1",
            AiProvider::OpenAiCompatible => "http://localhost:8080/v1",
            AiProvider::Anthropic => "https://api.anthropic.com/v1",
            AiProvider::OpenAi => "https://api.openai.com/v1",
            AiProvider::Google => "https://generativelanguage.googleapis.com/v1beta",
        }
    }
}

/// AI features (catch-up, summaries, Ask): off until the user turns them on.
/// A cloud provider is used only after the user consents to it. API keys
/// live in the keychain, never here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AiSettings {
    /// The master switch; nothing is sent to any model while it is off.
    pub enabled: bool,
    pub provider: AiProvider,
    /// The server URL; `provider`'s default when the provider changes.
    pub endpoint: String,
    /// The chat model, as the server names it; `None` until chosen.
    pub model: Option<String>,
    /// The model that embeds text for semantic search; `None` until chosen.
    pub embeddings_model: Option<String>,
    /// Semantic search for Ask: keep an index of message embeddings on this
    /// computer, made with `embeddings_model`. Off by default; with a cloud
    /// provider it sends the text of every indexed message to that company.
    pub semantic_search: bool,
    /// The cloud providers the user agreed to send messages to (`"anthropic"`),
    /// once each, in the consent dialog. Without its entry a cloud provider
    /// cannot be chosen or used. Delete all data removes it.
    pub cloud_consent: Vec<String>,
    /// Never send direct or group messages to a model that is not on this
    /// computer (a cloud API, or a server on another machine). On by default.
    pub never_send_dms: bool,
    /// The workspaces (`<provider>/<id>`) AI is opted in for. A workspace that
    /// is not listed sends nothing to any model, whatever `enabled` says.
    pub opted_in: Vec<String>,
}

impl AiSettings {
    /// Whether AI is opted in for `workspace`.
    pub fn is_opted_in(&self, workspace: &WorkspaceKey) -> bool {
        let key = workspace.to_string();
        self.opted_in.contains(&key)
    }

    /// Whether `provider` may be used: always for a local server, and for a
    /// cloud API only with the user's consent.
    pub fn has_consent(&self, provider: AiProvider) -> bool {
        !provider.is_cloud() || self.cloud_consent.iter().any(|c| c == provider.id())
    }

    /// A cloud provider named without its consent (a hand-edited file, or
    /// the consent withdrawn by Delete all data) reads as Ollama with its
    /// defaults and no model chosen, so nothing is sent to that company and
    /// the AI features show their usual "no model" state.
    pub fn withhold_unconsented(&mut self) {
        if self.has_consent(self.provider) {
            return;
        }
        self.provider = AiProvider::Ollama;
        self.endpoint = AiProvider::Ollama.default_endpoint().into();
        self.model = None;
        self.embeddings_model = None;
    }
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: AiProvider::Ollama,
            endpoint: AiProvider::Ollama.default_endpoint().into(),
            model: None,
            embeddings_model: None,
            semantic_search: false,
            cloud_consent: Vec::new(),
            never_send_dms: true,
            opted_in: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LogSettings {
    pub include_content: bool,
    /// The most detailed lines Parla writes to its log: `error`, `info` or
    /// `debug`. Applies at once.
    pub level: LogLevel,
}

/// How much Parla writes to `parla.log`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Only failures.
    Error,
    /// Failures, warnings and the main events (the default).
    #[default]
    Info,
    /// Everything, for a bug report.
    Debug,
}

/// What happens when Parla quits unexpectedly. Reports stay on this device
/// in every mode; nothing is sent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CrashReports {
    /// No report is written.
    Off,
    /// A redacted report is written, and the next launch asks whether to
    /// show or delete it (the default).
    #[default]
    Ask,
    /// A redacted report is written and kept without asking.
    Local,
}

/// The `locale` setting: `"system"` (follow the OS) or a code listed in
/// `i18n/locales.toml`, or the pseudo-locale `en-XA`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LocaleSetting {
    #[default]
    System,
    Code(String),
}

impl LocaleSetting {
    pub fn pref(&self) -> i18n::LocalePref {
        match self {
            Self::System => i18n::LocalePref::System,
            Self::Code(c) => c
                .parse()
                .map(i18n::LocalePref::Code)
                .unwrap_or(i18n::LocalePref::System),
        }
    }

    fn allowed() -> Vec<String> {
        let mut v = vec!["system".to_string()];
        v.extend(
            i18n::LocaleSet::embedded()
                .locales
                .iter()
                .map(|l| l.code.to_string()),
        );
        v.push(i18n::PSEUDO.to_string());
        v
    }
}

impl Serialize for LocaleSetting {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::System => s.serialize_str("system"),
            Self::Code(c) => s.serialize_str(c),
        }
    }
}

impl<'de> Deserialize<'de> for LocaleSetting {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        if raw == "system" {
            return Ok(Self::System);
        }
        let allowed = Self::allowed();
        if allowed.contains(&raw) {
            Ok(Self::Code(raw))
        } else {
            Err(serde::de::Error::custom(format!(
                "unknown locale {raw:?}, expected one of {}",
                allowed.join(", ")
            )))
        }
    }
}

impl JsonSchema for LocaleSetting {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "LocaleSetting".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string", "enum": Self::allowed() })
    }
}

/// Smallest and largest `ui_font_size`; values outside are clamped.
pub const UI_FONT_SIZE_RANGE: (f32, f32) = (10.0, 24.0);

fn clamp_ui_font_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v = <f32 as Deserialize>::deserialize(d)?;
    Ok(v.clamp(UI_FONT_SIZE_RANGE.0, UI_FONT_SIZE_RANGE.1))
}

/// Window behaviour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct WindowSettings {
    /// Reopen the main window at its last size and position (kept on a
    /// visible display).
    pub restore: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { restore: true }
    }
}

/// Composer preferences.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ComposerSettings {
    /// The command "Open in editor" runs, with the draft's file as its last
    /// argument, for example `zed --wait`, `code --wait` or `subl -w`. It is
    /// split into words (quotes group them) and never run through a shell.
    /// Empty: a GUI editor in `$VISUAL` or `$EDITOR`, else the system's
    /// default text app.
    pub external_editor: String,
}

/// Links from outside Parla.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LinkSettings {
    /// Ask the OS to send the providers' own link schemes (links into their
    /// apps) to Parla, which opens them as conversations. Off by default;
    /// turning it off gives the scheme back to the app that had it.
    pub open_in_parla: bool,
}

/// Plugin preferences. `app.db` holds the
/// install state; this is only what the user prefers. Plugin ids are
/// `[a-z0-9-]`, so they never collide with `auto_update` or `dev_paths`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginsSettings {
    /// Apply official plugin updates that ask for no new permissions, once
    /// per launch, in the background.
    pub auto_update: bool,
    /// Folders loaded as dev plugins (dev mode).
    pub dev_paths: Vec<String>,
    /// One entry per plugin id. Entries for ids that are not installed are
    /// kept and ignored.
    #[serde(flatten)]
    pub entries: BTreeMap<String, PluginEntry>,
}

impl Default for PluginsSettings {
    fn default() -> Self {
        Self {
            auto_update: true,
            dev_paths: Vec::new(),
            entries: BTreeMap::new(),
        }
    }
}

impl PluginsSettings {
    /// The entry for plugin `id`, if the file has one.
    pub fn entry(&self, id: &str) -> Option<&PluginEntry> {
        self.entries.get(id)
    }
}

/// Which release line a plugin follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PluginChannel {
    /// Stable releases only.
    #[default]
    Stable,
    /// Stable and prerelease versions.
    Beta,
}

impl PluginChannel {
    fn is_stable(&self) -> bool {
        *self == Self::Stable
    }
}

/// One plugin's preferences under `plugins.<id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PluginEntry {
    /// The switch on the plugin's settings card. `true` cannot revive a
    /// quarantined or blocked plugin.
    pub enabled: bool,
    /// Workspace keys (`<provider>/<id>`) the plugin runs in; absent means all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<String>>,
    /// Release line the plugin follows: `stable` (default) or `beta`.
    #[serde(skip_serializing_if = "PluginChannel::is_stable")]
    pub channel: PluginChannel,
    /// Exact version to stay on; absent means follow the channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// Values of the plugin's own `[[settings]]`. Settings of type `secret`
    /// live in the keychain, never here.
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub config: serde_json::Map<String, serde_json::Value>,
    /// Absolute path the user gave for a program a plugin declares in
    /// `[[capabilities.exec]]`, keyed by the bare program name. Programs a
    /// plugin does not declare are ignored by the resolver; paths that are
    /// not absolute and executable files are treated as "not found".
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub exec: BTreeMap<String, String>,
}

impl Default for PluginEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            workspaces: None,
            channel: PluginChannel::Stable,
            pin: None,
            config: serde_json::Map::new(),
            exec: BTreeMap::new(),
        }
    }
}

/// A plugin setting declared `secret` was about to be written to the
/// settings file; secrets go to the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSettingRejected {
    pub key: String,
}

impl std::fmt::Display for SecretSettingRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "plugin setting {:?} is secret and is never written to settings",
            self.key
        )
    }
}

impl std::error::Error for SecretSettingRejected {}

impl PluginEntry {
    /// Whether the plugin runs in workspace `key`: no list means every one.
    pub fn applies_to(&self, key: &WorkspaceKey) -> bool {
        match &self.workspaces {
            None => true,
            Some(list) => {
                let key = key.to_string();
                list.contains(&key)
            }
        }
    }

    /// Sets config `key` to `value`. `secret` is whether the manifest
    /// declares the key `secret`; such a key is rejected and nothing changes.
    pub fn set_config(
        &mut self,
        key: &str,
        value: serde_json::Value,
        secret: bool,
    ) -> Result<(), SecretSettingRejected> {
        if secret {
            return Err(SecretSettingRejected { key: key.into() });
        }
        self.config.insert(key.into(), value);
        Ok(())
    }
}

/// All user-visible settings. Unknown keys are tolerated (see `unknown_keys`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Settings {
    /// Editor pointer to the JSON schema shipped beside the file; ignored.
    #[serde(rename = "$schema")]
    pub schema: Option<String>,
    pub theme: ThemeSelection,
    pub ui_font_family: String,
    #[serde(deserialize_with = "clamp_ui_font_size")]
    #[schemars(range(min = 10.0, max = 24.0))]
    pub ui_font_size: f32,
    pub buffer_font_family: String,
    pub locale: LocaleSetting,
    pub density: Density,
    /// Global accent preset, applied live to both themes. Not the workspace `accent`.
    pub accent_preset: AccentPreset,
    /// App icon style: Dock and app switcher (macOS), window icons (Windows,
    /// Linux X11; Wayland follows the desktop's icon theme).
    pub app_icon: AppIconStyle,
    /// Reduce motion: follow the system, or force it on or off.
    pub reduce_motion: ReduceMotion,
    /// Composer send key.
    pub send_key: SendKey,
    pub composer: ComposerSettings,
    pub sidebar: SidebarSettings,
    pub messages: MessageSettings,
    pub notifications: NotificationSettings,
    pub performance: PerformanceSettings,
    pub send_later: SendLaterSettings,
    pub storage: StorageSettings,
    pub gifs: GifSettings,
    pub calls: CallSettings,
    pub updates: UpdateSettings,
    pub mcp: McpSettings,
    pub ai: AiSettings,
    pub log: LogSettings,
    /// Local crash reports: `off`, `ask` or `local`. Never sent anywhere.
    pub crash_reports: CrashReports,
    pub windows: WindowSettings,
    /// Menu-bar (tray) icon with workspace badges; closing the window keeps
    /// the app running in it. Off: closing the last window quits.
    pub tray: bool,
    /// macOS Dock icon: `always`, `with_window` to hide it while the window
    /// is closed (the `tray` icon keeps running), or `never` for the menu bar
    /// only. Ignored without `tray`.
    pub dock_icon: DockIcon,
    /// Register Parla as a login item. A login launch starts hidden, behind the
    /// menu-bar icon, with no window open.
    pub launch_at_login: bool,
    pub links: LinkSettings,
    pub plugins: PluginsSettings,
    /// Accent colour as `#rrggbb`, meaningful in a workspace settings file:
    /// the workspace rail and header use it, nothing else.
    pub accent: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: None,
            theme: ThemeSelection::default(),
            ui_font_family: "Inter".into(),
            ui_font_size: 14.0,
            buffer_font_family: "JetBrains Mono".into(),
            locale: LocaleSetting::System,
            density: Density::Compact,
            accent_preset: AccentPreset::Brand,
            app_icon: AppIconStyle::Auto,
            reduce_motion: ReduceMotion::System,
            send_key: SendKey::Enter,
            composer: ComposerSettings::default(),
            sidebar: SidebarSettings::default(),
            messages: MessageSettings::default(),
            notifications: NotificationSettings::default(),
            performance: PerformanceSettings::default(),
            send_later: SendLaterSettings::default(),
            storage: StorageSettings::default(),
            gifs: GifSettings::default(),
            calls: CallSettings::default(),
            updates: UpdateSettings::default(),
            mcp: McpSettings::default(),
            ai: AiSettings::default(),
            log: LogSettings::default(),
            crash_reports: CrashReports::Ask,
            windows: WindowSettings::default(),
            tray: true,
            dock_icon: DockIcon::Always,
            launch_at_login: false,
            links: LinkSettings::default(),
            plugins: PluginsSettings::default(),
            accent: None,
        }
    }
}
