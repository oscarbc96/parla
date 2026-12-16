//! The install dialog's words: turns the plugin host's
//! [`ConsentRequest`] (capability rows as ids) into the
//! [`components::plugin_install`] dialog's text, in the user's language.

use client_plugin_host::caps::{CardRow, Grant, Risk, card_rows};
use client_plugin_host::install::{ConsentRequest, MemoryNote, SourceChip, Summary};
use client_plugin_host::manifest::{DEFAULT_MEMORY_MB, LocalisedText, Manifest};
use components::icon::IconName;
use components::plugin_install::{CapabilityRisk, CapabilityRow, PackageCheck, PluginInstallInfo};
use i18n::Localizer;

use super::official;

/// The dialog's content for `consent`.
pub fn install_info(l: &Localizer, consent: &ConsentRequest) -> PluginInstallInfo {
    let s = &consent.summary;
    let official = official::get(s.id.as_str());
    let name = match (official, &s.name) {
        (Some(o), _) => o.title.to_owned(),
        (None, LocalisedText::Literal(name)) => name.clone(),
        (None, LocalisedText::Key(_)) => s.id.as_str().to_owned(),
    };
    let mut rows: Vec<CapabilityRow> = consent.rows.iter().map(|r| row(l, r)).collect();
    if consent.memory.above_default {
        rows.push(CapabilityRow {
            icon: IconName::Server,
            title: t!(l, "plugin-cap-memory", mb = consent.memory.cap_mb)
                .into_owned()
                .into(),
            detail: None,
            code: code(
                "limits",
                &[format!("memory_mb = {}", consent.memory.cap_mb)],
            ),
            risk: CapabilityRisk::Low,
        });
    }
    PluginInstallInfo {
        name: name.into(),
        version: s.version.to_string().into(),
        authors: (!s.authors.is_empty()).then(|| s.authors.join(", ").into()),
        repository: s.repository.as_ref().map(|r| {
            r.trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .to_owned()
                .into()
        }),
        source_url: s.repository.clone().map(Into::into),
        glyph: official.map_or(IconName::Plug, |o| o.glyph),
        official: official.is_some(),
        check: match consent.source {
            SourceChip::ChecksumVerified => PackageCheck::Verified,
            SourceChip::UnverifiedFile => PackageCheck::Unverified,
        },
        rows,
        data_only: s.data,
        memory_mb: consent.memory.cap_mb,
        reuses_data: consent.reuses_data,
        toml: consent.toml.clone().into(),
    }
}

/// What the dialog would show for official plugin `id` from the catalog's
/// own manifest, before any download (the design scenarios use it).
pub fn catalog_consent(id: &str) -> Option<ConsentRequest> {
    let m = official::manifest(id)?;
    let toml = official::manifest_source(id)?;
    Some(manifest_consent(&m, toml, SourceChip::ChecksumVerified))
}

/// What the dialog would show for `plugin.toml` text `toml` chosen with
/// "Install from file…" (unverified), before staging (the design scenarios
/// use it). `None` when the manifest does not parse.
pub fn file_consent(toml: &str) -> Option<ConsentRequest> {
    let m = client_plugin_host::manifest::parse(
        toml,
        client_plugin_host::manifest::ManifestSource::Package,
    )
    .ok()?;
    Some(manifest_consent(&m, toml, SourceChip::UnverifiedFile))
}

/// What the dialog shows for manifest `m` (its `plugin.toml` text is
/// `toml`) from `source`, with no earlier data and no `exec` path resolved.
pub fn manifest_consent(m: &Manifest, toml: &str, source: SourceChip) -> ConsentRequest {
    let cap_mb = m.limits.memory_mb;
    ConsentRequest {
        summary: Summary {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            authors: m.authors.clone(),
            repository: m.repository.clone(),
            data: m.is_data(),
        },
        rows: if m.is_data() {
            Vec::new()
        } else {
            card_rows(m)
        },
        source,
        memory: MemoryNote {
            cap_mb,
            above_default: cap_mb > DEFAULT_MEMORY_MB,
        },
        toml: toml.to_owned(),
        reuses_data: false,
        grant: Grant::from_manifest(m),
    }
}

/// The manifest key and its values on one line, in the code font.
fn code(key: &str, args: &[String]) -> gpui::SharedString {
    if args.is_empty() {
        return key.to_owned().into();
    }
    [key, " · ", &args.join(", ")].concat().into()
}

fn risk(r: Risk) -> CapabilityRisk {
    match r {
        Risk::Low => CapabilityRisk::Low,
        Risk::Medium => CapabilityRisk::Medium,
        Risk::Writes => CapabilityRisk::Writes,
    }
}

/// A read area: its title and manifest spelling.
fn read_row(l: &Localizer, id: &str) -> Option<(String, &'static str)> {
    Some(match id {
        "plugin-cap-workspace-read" => (
            t!(l, "plugin-cap-workspace-read").into_owned(),
            "workspace:read",
        ),
        "plugin-cap-conversations-read" => (
            t!(l, "plugin-cap-conversations-read").into_owned(),
            "conversations:read",
        ),
        "plugin-cap-messages-read" => (
            t!(l, "plugin-cap-messages-read").into_owned(),
            "messages:read",
        ),
        "plugin-cap-history-read" => (
            t!(l, "plugin-cap-history-read").into_owned(),
            "history:read",
        ),
        "plugin-cap-dms-read" => (t!(l, "plugin-cap-dms-read").into_owned(), "dms:read"),
        "plugin-cap-people-read" => (t!(l, "plugin-cap-people-read").into_owned(), "people:read"),
        "plugin-cap-search-read" => (t!(l, "plugin-cap-search-read").into_owned(), "search:read"),
        "plugin-cap-files-read" => (t!(l, "plugin-cap-files-read").into_owned(), "files:read"),
        "plugin-cap-reminders-read" => (
            t!(l, "plugin-cap-reminders-read").into_owned(),
            "reminders:read",
        ),
        "plugin-cap-scheduled-read" => (
            t!(l, "plugin-cap-scheduled-read").into_owned(),
            "scheduled:read",
        ),
        "plugin-cap-saved-read" => (t!(l, "plugin-cap-saved-read").into_owned(), "saved:read"),
        "plugin-cap-pins-read" => (t!(l, "plugin-cap-pins-read").into_owned(), "pins:read"),
        "plugin-cap-status-read" => (t!(l, "plugin-cap-status-read").into_owned(), "status:read"),
        _ => return None,
    })
}

/// A write area: its title and manifest spelling.
fn write_row(l: &Localizer, id: &str) -> Option<(String, &'static str)> {
    Some(match id {
        "plugin-cap-messages-write" => (
            t!(l, "plugin-cap-messages-write").into_owned(),
            "messages:write",
        ),
        "plugin-cap-messages-edit" => (
            t!(l, "plugin-cap-messages-edit").into_owned(),
            "messages:edit",
        ),
        "plugin-cap-reactions-write" => (
            t!(l, "plugin-cap-reactions-write").into_owned(),
            "reactions:write",
        ),
        "plugin-cap-reminders-write" => (
            t!(l, "plugin-cap-reminders-write").into_owned(),
            "reminders:write",
        ),
        "plugin-cap-scheduled-write" => (
            t!(l, "plugin-cap-scheduled-write").into_owned(),
            "scheduled:write",
        ),
        "plugin-cap-files-write" => (t!(l, "plugin-cap-files-write").into_owned(), "files:write"),
        "plugin-cap-status-write" => (
            t!(l, "plugin-cap-status-write").into_owned(),
            "status:write",
        ),
        "plugin-cap-saved-write" => (t!(l, "plugin-cap-saved-write").into_owned(), "saved:write"),
        "plugin-cap-pins-write" => (t!(l, "plugin-cap-pins-write").into_owned(), "pins:write"),
        "plugin-cap-read-state-write" => (
            t!(l, "plugin-cap-read-state-write").into_owned(),
            "read_state:write",
        ),
        _ => return None,
    })
}

/// One capability row in the user's language.
fn row(l: &Localizer, r: &CardRow) -> CapabilityRow {
    let args = &r.args;
    let mut detail = None;
    let (icon, title, line) = if let Some((title, area)) = read_row(l, r.id) {
        (
            IconName::Eye,
            title,
            code("workspace_read", &[area.to_owned()]),
        )
    } else if let Some((title, area)) = write_row(l, r.id) {
        detail = Some(t!(l, "plugin-cap-writes-detail").into_owned());
        (
            IconName::Pencil,
            title,
            code("workspace_write", &[area.to_owned()]),
        )
    } else {
        match r.id {
            "plugin-cap-network" => (
                IconName::Globe,
                t!(l, "plugin-cap-network", count = args.len()).into_owned(),
                code("network", args),
            ),
            "plugin-cap-network-wildcard" => {
                // `*.name` entries read as the domain they cover.
                let name = args
                    .first()
                    .map(|h| h.strip_prefix("*.").unwrap_or(h).to_owned())
                    .unwrap_or_default();
                (
                    IconName::Globe,
                    t!(
                        l,
                        "plugin-cap-network-wildcard",
                        count = args.len(),
                        name = name
                    )
                    .into_owned(),
                    code("network", args),
                )
            }
            "plugin-cap-web" => (
                IconName::Globe,
                t!(l, "plugin-cap-web", count = args.len()).into_owned(),
                code("web", args),
            ),
            "plugin-cap-storage" => (
                IconName::Server,
                t!(l, "plugin-cap-storage").into_owned(),
                code("storage", &[]),
            ),
            "plugin-cap-windows" => (
                IconName::External,
                t!(l, "plugin-cap-windows").into_owned(),
                code("windows", &[]),
            ),
            "plugin-cap-panel" => (
                IconName::PanelRight,
                t!(l, "plugin-cap-panel").into_owned(),
                code("panel", &[]),
            ),
            "plugin-cap-notifications" => (
                IconName::Bell,
                t!(l, "plugin-cap-notifications").into_owned(),
                code("notifications", &[]),
            ),
            "plugin-cap-clipboard-write" => (
                IconName::Copy,
                t!(l, "plugin-cap-clipboard-write").into_owned(),
                code("clipboard_write", &[]),
            ),
            "plugin-cap-exec" => {
                let program = args.first().cloned().unwrap_or_default();
                detail = Some(t!(l, "plugin-cap-exec-detail").into_owned());
                (
                    IconName::Command,
                    t!(l, "plugin-cap-exec", program = program.clone()).into_owned(),
                    code("exec", &[program]),
                )
            }
            "plugin-cap-composer-check" => (
                IconName::Compose,
                t!(l, "plugin-cap-composer-check").into_owned(),
                code("composer_transforms", &[]),
            ),
            "plugin-cap-notification-filter" => (
                IconName::Filter,
                t!(l, "plugin-cap-notification-filter").into_owned(),
                code("notification_filter", &[]),
            ),
            "plugin-cap-renderer" => (
                IconName::Link,
                t!(l, "plugin-cap-renderer", count = args.len()).into_owned(),
                code("renderers", args),
            ),
            "plugin-cap-hooks" => (
                IconName::Zap,
                t!(l, "plugin-cap-hooks").into_owned(),
                code("hooks", args),
            ),
            "plugin-cap-adds-commands" => (
                IconName::Command,
                t!(l, "plugin-cap-adds-commands").into_owned(),
                code("commands", &[]),
            ),
            "plugin-cap-adds-slash-commands" => (
                IconName::Command,
                t!(l, "plugin-cap-adds-slash-commands").into_owned(),
                code("slash_commands", &[]),
            ),
            "plugin-cap-adds-message-actions" => (
                IconName::More,
                t!(l, "plugin-cap-adds-message-actions").into_owned(),
                code("message_actions", &[]),
            ),
            "plugin-cap-adds-media-providers" => (
                IconName::Gif,
                t!(l, "plugin-cap-adds-media-providers").into_owned(),
                code("media_providers", &[]),
            ),
            "plugin-cap-adds-mcp-tools" => (
                IconName::Sliders,
                t!(l, "plugin-cap-adds-mcp-tools").into_owned(),
                code("mcp_tools", &[]),
            ),
            "plugin-cap-can-send-what-it-reads" => (
                IconName::Alert,
                t!(l, "plugin-cap-can-send-what-it-reads").into_owned(),
                args.join(", ").into(),
            ),
            // A row this build has no words for: its id, so it is never
            // hidden from the user.
            other => (IconName::Info, other.to_owned(), code("", args)),
        }
    };
    CapabilityRow {
        icon,
        title: title.into(),
        detail: detail.map(Into::into),
        code: line,
        risk: risk(r.risk),
    }
}
