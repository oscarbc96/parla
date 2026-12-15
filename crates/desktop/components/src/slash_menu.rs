//! The built-in slash commands the composer menu lists.
//!
//! Only commands whose capability the provider has are offered; anything else
//! typed after a `/` is "not supported in Parla".

use std::sync::Arc;

use domain::Capabilities;
use gpui::{App, Global, SharedString};
use i18n::Localizer;

/// Where a slash command comes from, shown as the row's badge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashSource {
    /// Parla or the provider's own command.
    Builtin,
    /// A command the workspace defines.
    Workspace,
    /// A command a plugin adds, with the plugin's display name (its manifest
    /// `name`).
    Plugin(SharedString),
}

/// A slash command an installed plugin adds (its manifest `[[slash]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginSlash {
    /// Command name without the slash.
    pub name: SharedString,
    /// The manifest's one-line description.
    pub description: SharedString,
    /// The plugin's display name.
    pub plugin: SharedString,
}

/// The slash commands of the installed plugins, set by the app; the menu
/// lists them after the built-ins.
#[derive(Clone, Debug, Default)]
pub struct PluginSlashCommands(pub Arc<[PluginSlash]>);

impl Global for PluginSlashCommands {}

impl SlashSource {
    /// The badge text, in the active language.
    pub fn label(&self, l: &Localizer) -> String {
        match self {
            Self::Builtin => t!(l, "slash-source-builtin"),
            Self::Workspace => t!(l, "slash-source-workspace"),
            Self::Plugin(name) => t!(l, "slash-source-plugin", plugin = name.to_string()),
        }
        .into_owned()
    }
}

/// One row of the slash menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashEntry {
    /// Command name without the slash.
    pub name: SharedString,
    /// Where the command comes from.
    pub source: SlashSource,
    /// The row's description when the command brings its own (a plugin's);
    /// `None` for a built-in, described by [`description`].
    pub description: Option<SharedString>,
    /// An argument hint shown beside the name (an app command's `usage`).
    pub hint: Option<SharedString>,
}

impl SlashEntry {
    fn builtin(name: &'static str) -> Self {
        Self {
            name: name.into(),
            source: SlashSource::Builtin,
            description: None,
            hint: None,
        }
    }
}

/// Every built-in command with the capability that enables it.
type Enabled = fn(&Capabilities) -> bool;

const COMMANDS: [(&str, Enabled); 14] = [
    ("remind", |c| c.reminders),
    ("dnd", |c| c.dnd),
    ("status", |c| c.status),
    ("away", |c| c.presence),
    ("active", |c| c.presence),
    // The channel commands are channel admin calls.
    ("invite", |c| c.channel_admin),
    ("topic", |c| c.channel_admin),
    ("leave", |c| c.channel_admin),
    // Parla keeps its own levels without provider ones, and opens or sends
    // through the provider's ordinary calls: no capability.
    ("mute", |_| true),
    ("msg", |_| true),
    ("me", |c| c.me_messages),
    // Parla keeps the flag itself, per conversation: no capability.
    ("collapse", |_| true),
    ("expand", |_| true),
    // Appends a shrug to the message; Parla does it, so no capability.
    (SHRUG, |_| true),
];

/// The command that appends [`SHRUG_TEXT`] to a message.
pub const SHRUG: &str = "shrug";

/// The command that opens the GIF picker.
pub const GIF: &str = "gif";

/// What `/shrug` appends.
pub const SHRUG_TEXT: &str = "\u{af}\\_(\u{30c4})_/\u{af}";

/// The text of `body` after its first `words` whitespace-separated words,
/// trimmed, with the spans inside it moved back by the removed prefix (those
/// in the prefix are dropped). `None` when `body` has fewer words.
pub fn words_after(body: &domain::ComposedText, words: usize) -> Option<domain::ComposedText> {
    let mut rest = body.text.as_ref();
    for _ in 0..words {
        rest = rest.trim_start();
        if rest.is_empty() {
            return None;
        }
        rest = &rest[rest.find(char::is_whitespace).unwrap_or(rest.len())..];
    }
    let arg = rest.trim_start();
    let removed = body.text.len() - arg.len();
    let arg = arg.trim_end();
    let spans = body
        .spans
        .iter()
        .filter(|s| s.range.start >= removed && s.range.end <= removed + arg.len())
        .map(|s| domain::ComposedSpan {
            range: s.range.start - removed..s.range.end - removed,
            inline: s.inline.clone(),
        })
        .collect();
    Some(domain::ComposedText::new(arg, spans))
}

/// `text` of a `/shrug [text]` line with the shrug appended, or `None` when the
/// line is another command. The text after the name keeps its spans.
pub fn expand_shrug(body: &domain::ComposedText) -> Option<domain::ComposedText> {
    let rest = body.text.strip_prefix('/')?;
    let name_len = rest.find(char::is_whitespace).unwrap_or(rest.len());
    if !rest[..name_len].eq_ignore_ascii_case(SHRUG) {
        return None;
    }
    let arg = words_after(body, 1)?;
    let mut text = arg.text.to_string();
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(SHRUG_TEXT);
    Some(domain::ComposedText::new(&text, arg.spans))
}

/// Whether the provider supports the built-in command `name` (any case).
pub fn available(caps: &Capabilities, name: &str) -> bool {
    COMMANDS
        .iter()
        .any(|(n, on)| n.eq_ignore_ascii_case(name) && on(caps))
}

/// Whether `name` is a command of Parla or the provider (any case), `/gif`
/// included, whatever the provider supports: those win over a plugin's.
pub fn is_builtin(name: &str) -> bool {
    name.eq_ignore_ascii_case(GIF) || COMMANDS.iter().any(|(b, _)| name.eq_ignore_ascii_case(b))
}

/// The usage line of an app command: `/name usage`, or `/name` without a hint.
pub fn app_usage(c: &domain::AppCommand) -> String {
    if c.usage.is_empty() {
        format!("/{}", c.name)
    } else {
        format!("/{} {}", c.name, c.usage)
    }
}

/// The plugin command named `name` (any case), unless a built-in has the name.
pub fn plugin_command(name: &str, cx: &App) -> Option<PluginSlash> {
    if is_builtin(name) {
        return None;
    }
    let PluginSlashCommands(list) = cx.try_global::<PluginSlashCommands>()?;
    list.iter()
        .find(|c| c.name.eq_ignore_ascii_case(name))
        .cloned()
}

/// The commands offered for the typed `prefix` (the name so far, without the slash).
pub fn entries(caps: &Capabilities, prefix: &str, cx: &App) -> Vec<SlashEntry> {
    entries_with(caps, &[], prefix, cx)
}

/// [`entries`] with the workspace's `app` commands, listed after the built-ins
/// and `/gif` and before the plugins' commands; one named like a built-in or
/// like an earlier app command is left out.
pub fn entries_with(
    caps: &Capabilities,
    app: &[domain::AppCommand],
    prefix: &str,
    cx: &App,
) -> Vec<SlashEntry> {
    let p = prefix.to_ascii_lowercase();
    let mut out: Vec<SlashEntry> = COMMANDS
        .iter()
        .filter(|(n, on)| n.starts_with(&p) && on(caps))
        .map(|(name, _)| SlashEntry::builtin(name))
        .collect();
    // `/gif` is Parla's own picker, offered only when a GIF source is installed.
    if GIF.starts_with(&p) && crate::gif_picker::enabled(cx) {
        out.push(SlashEntry::builtin(GIF));
    }
    for c in app {
        let taken = |out: &[SlashEntry]| out.iter().any(|e| e.name.eq_ignore_ascii_case(&c.name));
        if c.name.starts_with(&p) && !is_builtin(&c.name) && !taken(&out) {
            out.push(SlashEntry {
                name: c.name.clone().into(),
                source: SlashSource::Workspace,
                description: Some(c.description.clone().into()),
                hint: (!c.usage.is_empty()).then(|| c.usage.clone().into()),
            });
        }
    }
    // Then the plugins' commands; one named like a built-in or an app
    // command is left out (those run instead).
    if let Some(PluginSlashCommands(list)) = cx.try_global::<PluginSlashCommands>() {
        let app_named = |n: &str| app.iter().any(|a| a.name.eq_ignore_ascii_case(n));
        out.extend(
            list.iter()
                .filter(|c| {
                    c.name
                        .get(..p.len())
                        .is_some_and(|head| head.eq_ignore_ascii_case(&p))
                        && !is_builtin(&c.name)
                        && !app_named(&c.name)
                })
                .map(|c| SlashEntry {
                    name: c.name.clone(),
                    source: SlashSource::Plugin(c.plugin.clone()),
                    description: Some(c.description.clone()),
                    hint: None,
                }),
        );
    }
    out
}

/// The command name being typed when `text` is a `/` plus name characters only
/// (`Some("")` for a bare `/`); `None` once an argument starts or for ordinary text.
pub fn query(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    (!rest.contains(char::is_whitespace)).then_some(rest)
}

/// The byte range of a leading `/command` word (the slash and its name), drawn
/// as a token in the composer; `None` without a name after the slash.
pub fn command_span(text: &str) -> Option<std::ops::Range<usize>> {
    let rest = text.strip_prefix('/')?;
    let name = rest.find(char::is_whitespace).unwrap_or(rest.len());
    (name > 0).then_some(0..1 + name)
}

/// One line saying what a built-in command does, in the active language.
pub fn description(l: &Localizer, name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "remind" => t!(l, "slash-desc-remind"),
        "dnd" => t!(l, "slash-desc-dnd"),
        "status" => t!(l, "slash-desc-status"),
        "away" => t!(l, "slash-desc-away"),
        "active" => t!(l, "slash-desc-active"),
        "invite" => t!(l, "slash-desc-invite"),
        "topic" => t!(l, "slash-desc-topic"),
        "leave" => t!(l, "slash-desc-leave"),
        "mute" => t!(l, "slash-desc-mute"),
        "msg" => t!(l, "slash-desc-msg"),
        "me" => t!(l, "slash-desc-me"),
        "collapse" => t!(l, "slash-desc-collapse"),
        "expand" => t!(l, "slash-desc-expand"),
        "shrug" => t!(l, "slash-desc-shrug"),
        "gif" => t!(l, "slash-desc-gif"),
        _ => return String::new(),
    }
    .into_owned()
}

/// The usage line of a built-in command, in the active language.
pub fn usage(l: &Localizer, name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "remind" => t!(l, "slash-usage-remind"),
        "dnd" => t!(l, "slash-usage-dnd"),
        "status" => t!(l, "slash-usage-status"),
        "away" => t!(l, "slash-usage-away"),
        "active" => t!(l, "slash-usage-active"),
        "invite" => t!(l, "slash-usage-invite"),
        "topic" => t!(l, "slash-usage-topic"),
        "leave" => t!(l, "slash-usage-leave"),
        "mute" => t!(l, "slash-usage-mute"),
        "msg" => t!(l, "slash-usage-msg"),
        "me" => t!(l, "slash-usage-me"),
        "collapse" => t!(l, "slash-usage-collapse"),
        "expand" => t!(l, "slash-usage-expand"),
        "shrug" => t!(l, "slash-usage-shrug"),
        "gif" => t!(l, "slash-usage-gif"),
        other => return format!("/{other}"),
    }
    .into_owned()
}
