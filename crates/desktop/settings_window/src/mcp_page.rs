//! The External AI integrations page of the Settings window (the SettingsMCP
//! board): the local server switch and its state in the header, then three
//! sections. Shared holds each workspace's policy (shared, writes allowed, ask
//! before each write), the tool list and the audit log; MCP server holds Copy
//! client config; Command line holds the command and the agent skill. The
//! policy keys are read by the MCP host on every reload, so a change applies at
//! once.

use components::a11y::Named as _;
use std::path::Path;

use components::controls::{ButtonKind, button, check_box, compact, on_activate_app};
use components::settings_controls::{settings_row, switch, tag};
use gpui::{Context, div, prelude::*};
use mcp::skill::{Agent, SkillInstaller};
use settings::Settings;
use themes::{ActiveTheme as _, metrics};

use super::{SettingChange, SettingsView, json_text, owned};

/// The copy button's key in `components::copy_feedback`.
const MCP_COPY_KEY: &str = "settings-mcp-copy-config";

/// One of a workspace's MCP policy switches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpWorkspaceField {
    Enabled,
    AllowWrites,
    ConfirmWrites,
}

impl McpWorkspaceField {
    fn key(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::AllowWrites => "allow_writes",
            Self::ConfirmWrites => "confirm_writes",
        }
    }
}

/// One edit an MCP page control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum McpChange {
    Enabled(bool),
    /// A workspace's policy switch; the first field is its `<provider>/<id>`.
    Workspace(String, McpWorkspaceField, bool),
}

impl McpChange {
    pub fn key_path(&self) -> Vec<String> {
        match self {
            Self::Enabled(_) => owned(&["mcp", "enabled"]),
            Self::Workspace(key, field, _) => {
                vec![
                    "mcp".into(),
                    "workspaces".into(),
                    key.clone(),
                    field.key().into(),
                ]
            }
        }
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::Enabled(v) | Self::Workspace(_, _, v) => json_text(v),
        }
    }
}

impl SettingChange for McpChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        McpChange::raw_json(self)
    }
}

/// The client config Copy client config puts on the clipboard: the common
/// `mcpServers` shape, launching this binary with `mcp`.
pub fn mcp_client_config(exe: &Path) -> String {
    let v = serde_json::json!({
        "mcpServers": {
            "parla": { "command": exe.display().to_string(), "args": ["mcp"] }
        }
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// The workspaces the page lists: every signed-in account, then any other
/// workspace the file already has a policy for. `(key, name)`.
fn workspace_rows(s: &Settings, cx: &gpui::App) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = super::host(cx)
        .account_infos(cx)
        .into_iter()
        .map(|a| (a.key.to_string(), a.name.to_string()))
        .collect();
    for key in s.mcp.workspaces.keys() {
        if !rows.iter().any(|(k, _)| k == key) {
            rows.push((key.clone(), key.clone()));
        }
    }
    rows
}

/// How many tools the server offers (the tools heading names it).
pub(super) fn tool_count() -> usize {
    mcp::server::tool_kinds().len()
}

/// A card of the page: the board's caps title, if any, over `body`.
fn card(
    colors: &themes::ThemeColors,
    subtle: gpui::Hsla,
    title: Option<String>,
    body: gpui::Div,
) -> gpui::Div {
    div()
        .flex()
        .min_w_0()
        .flex_col()
        .gap(metrics::SPACE_4)
        .p(metrics::SPACE_5)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.surface_background)
        .children(title.map(|title| {
            div()
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(subtle)
                .child(title.to_uppercase())
        }))
        .child(body)
}

fn finish_cli_operation(
    view: &mut SettingsView,
    result: std::io::Result<()>,
    cx: &mut Context<SettingsView>,
) {
    match result {
        Ok(()) => view.error = None,
        Err(error) => {
            let l = i18n::gpui::localizer(cx);
            view.error =
                Some(t!(l, "settings-mcp-cli-error", reason = error.to_string()).into_owned());
        }
    }
    cx.notify();
}

fn finish_skill_operation(
    view: &mut SettingsView,
    result: std::io::Result<()>,
    cx: &mut Context<SettingsView>,
) {
    match result {
        Ok(()) => view.error = None,
        Err(error) => {
            let l = i18n::gpui::localizer(cx);
            view.error =
                Some(t!(l, "settings-mcp-skill-error", reason = error.to_string()).into_owned());
        }
    }
    cx.notify();
}

/// The element id of an agent's check box.
fn skill_box_id(agent: Agent) -> &'static str {
    match agent {
        Agent::ClaudeCode => "settings-mcp-skill-claude",
        Agent::Opencode => "settings-mcp-skill-opencode",
        Agent::Codex => "settings-mcp-skill-codex",
    }
}

impl SettingsView {
    /// The agent skill part of the Command line card: a box per agent found,
    /// then Install and, once installed, Uninstall.
    fn agent_skill(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let (subtle, border) = (tokens.text_subtle, tokens.border_control);
        let soft = tokens.success_soft;
        let border_subtle = tokens.border_subtle;
        let installer = self
            .skill_installer
            .clone()
            .or_else(|| SkillInstaller::discover().ok());
        let found = installer.as_ref().map_or_else(Vec::new, |i| i.found());
        let mut body = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .pt(metrics::SPACE_4)
            .border_t(metrics::border_width_hairline())
            .border_color(border_subtle)
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(t!(l, "settings-mcp-skill-desc").into_owned()),
            );
        let Some(installer) = installer else {
            return body;
        };
        if found.is_empty() {
            body = body.child(
                div()
                    .debug_selector(|| "settings-mcp-skill-none".into())
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-mcp-skill-none").into_owned()),
            );
        }
        let mut ticked = Vec::new();
        for &agent in &found {
            let on = !self.skill_unticked.contains(&agent);
            if on {
                ticked.push(agent);
            }
            let id = skill_box_id(agent);
            let installed = installer
                .is_installed(agent)
                .then(|| t!(l, "settings-mcp-skill-installed").into_owned());
            let description = installed.clone();
            let row = self.wire(
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .when(self.a11y, |el| {
                        el.role(gpui::Role::CheckBox)
                            .aria_label(agent.name())
                            .aria_toggled(if on {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .when_some(description, |el, text| el.aria_description(text))
                    })
                    .flex()
                    .self_start()
                    .p(metrics::SPACE_2)
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .rounded(metrics::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(components::controls::focus_style(&colors))
                    .child(check_box("check", on, &colors, border))
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text)
                            .child(agent.name()),
                    )
                    .children(installed.map(|text| tag(text, soft, colors.text))),
                cx,
                move |view, _, cx| {
                    if let Some(at) = view.skill_unticked.iter().position(|a| *a == agent) {
                        view.skill_unticked.remove(at);
                    } else {
                        view.skill_unticked.push(agent);
                    }
                    cx.notify();
                },
            );
            body = body.child(row);
        }

        let can_install = !ticked.is_empty();
        let install_installer = installer.clone();
        let install = self.wire(
            compact(button(
                "settings-mcp-skill-install",
                t!(l, "settings-mcp-skill-install").into_owned(),
                ButtonKind::Secondary,
                can_install,
                &colors,
            ))
            .when(self.a11y, |el| {
                el.a11y_button(true, || {
                    components::a11y::disabled_label(
                        t!(l, "settings-mcp-skill-install").into_owned(),
                        !can_install,
                        l,
                    )
                })
            })
            .debug_selector(|| "settings-mcp-skill-install".into()),
            cx,
            move |view, _, cx| {
                if can_install {
                    let result = install_installer.install(&ticked);
                    finish_skill_operation(view, result, cx);
                }
            },
        );
        let mut buttons = div()
            .flex()
            .flex_wrap()
            .gap(metrics::SPACE_3)
            .child(install);
        if installer.any_installed() {
            let uninstall = self.wire(
                compact(button(
                    "settings-mcp-skill-uninstall",
                    t!(l, "settings-mcp-skill-uninstall").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .when(self.a11y, |el| {
                    el.a11y_button(true, || t!(l, "settings-mcp-skill-uninstall").into_owned())
                })
                .debug_selector(|| "settings-mcp-skill-uninstall".into()),
                cx,
                move |view, _, cx| {
                    let result = installer.uninstall();
                    finish_skill_operation(view, result, cx);
                },
            );
            buttons = buttons.child(uninstall);
        }
        body.child(buttons)
    }

    pub(super) fn mcp_page(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        // Opened straight on this page: read the audit table's rows once.
        if self.mcp_recent.is_none() && self._mcp_recent_task.is_none() {
            self.load_recent_audit(cx);
        }
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let status_colors = *cx.theme().status();
        let s = self.settings(cx);

        let enabled = self.wire(
            switch(
                "settings-mcp-enabled",
                s.mcp.enabled,
                &colors,
                themes::parla_tokens(cx.theme()).switch_thumb,
            )
            .a11y_switch(
                self.a11y,
                || t!(l, "settings-mcp-enabled").into_owned(),
                s.mcp.enabled,
            ),
            cx,
            |v, _, cx| {
                let on = !v.settings(cx).mcp.enabled;
                v.apply(McpChange::Enabled(on), cx)
            },
        );
        let (status_label, status_color) = if s.mcp.enabled {
            (
                t!(l, "settings-mcp-running").into_owned(),
                status_colors.success,
            )
        } else {
            (t!(l, "settings-mcp-off").into_owned(), colors.text_muted)
        };
        let status_selector = if s.mcp.enabled {
            "settings-mcp-running"
        } else {
            "settings-mcp-off"
        };
        let status = div()
            .debug_selector(move || status_selector.to_string())
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .flex_none()
                    .size(metrics::SPACE_3)
                    .rounded(metrics::radius_full())
                    .bg(status_color),
            )
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(colors.text)
                    .child(status_label),
            );

        let copy = self.wire(
            components::copy_feedback::small_button(
                "settings-mcp-copy-config",
                MCP_COPY_KEY,
                t!(l, "settings-mcp-copy-config").into_owned(),
                ButtonKind::Secondary,
                cx.theme(),
                cx,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-mcp-copy-config").into_owned())
            })
            .debug_selector(|| "settings-mcp-copy-config".into()),
            cx,
            |_, _, cx| {
                let exe = std::env::current_exe().unwrap_or_else(|_| "parla".into());
                components::copy_feedback::copy(
                    MCP_COPY_KEY,
                    gpui::ClipboardItem::new_string(mcp_client_config(&exe)),
                    cx,
                );
            },
        );
        let transport_card = card(
            &colors,
            subtle,
            Some(t!(l, "settings-mcp-config").into_owned()),
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(subtle)
                        .child(t!(l, "settings-mcp-config-help").into_owned()),
                )
                .child(div().self_start().child(copy)),
        );

        let installer = self
            .cli_installer
            .clone()
            .or_else(|| mcp::cli_install::Installer::discover().ok());
        let install_status = installer
            .as_ref()
            .map_or(mcp::cli_install::InstallStatus::Occupied, |installer| {
                installer.status()
            });
        let installed = install_status == mcp::cli_install::InstallStatus::Installed;
        let (action_id, action_label) = if installed {
            ("settings-mcp-cli-uninstall", "settings-mcp-cli-uninstall")
        } else {
            ("settings-mcp-cli-install", "settings-mcp-cli-install")
        };
        let action_enabled =
            installer.is_some() && install_status != mcp::cli_install::InstallStatus::Occupied;
        let action_installer = installer.clone();
        let action = self.wire(
            compact(button(
                action_id,
                l.format("parla", action_label, None).into_owned(),
                ButtonKind::Secondary,
                action_enabled,
                &colors,
            ))
            .when(self.a11y, |el| {
                el.a11y_button(true, || {
                    components::a11y::disabled_label(
                        l.format("parla", action_label, None).into_owned(),
                        !action_enabled,
                        l,
                    )
                })
            })
            .debug_selector(move || action_id.into()),
            cx,
            move |view, _, cx| {
                let Some(installer) = &action_installer else {
                    return;
                };
                let result = if installed {
                    installer.uninstall()
                } else {
                    installer.install()
                };
                finish_cli_operation(view, result, cx);
            },
        );
        let mut cli_buttons = div().flex().flex_wrap().gap(metrics::SPACE_3).child(action);
        if installed && let Some(installer) = &installer {
            let link = installer.link().to_path_buf();
            let show = self.wire(
                compact(button(
                    "settings-mcp-cli-show-path",
                    t!(l, "settings-mcp-cli-show-path").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                ))
                .when(self.a11y, |el| {
                    el.a11y_button(true, || t!(l, "settings-mcp-cli-show-path").into_owned())
                })
                .debug_selector(|| "settings-mcp-cli-show-path".into()),
                cx,
                move |_, _, cx| cx.reveal_path(&link),
            );
            cli_buttons = cli_buttons.child(show);
        }
        let cli_path = installer
            .as_ref()
            .map_or_else(|| "parla".into(), |i| i.link().display().to_string());
        let mut cli_body = div().flex().flex_col().gap(metrics::SPACE_4).child(
            div()
                .debug_selector(|| "settings-mcp-cli-path".into())
                .truncate()
                .font_family(components::live_settings::code_font(cx))
                .text_size(metrics::font_size_xs())
                .text_color(colors.text)
                .child(cli_path),
        );
        if installer.is_none() {
            cli_body = cli_body.child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(status_colors.warning)
                    .child(t!(l, "settings-mcp-cli-unavailable").into_owned()),
            );
        } else if install_status == mcp::cli_install::InstallStatus::Occupied {
            cli_body = cli_body.child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(status_colors.warning)
                    .child(t!(l, "settings-mcp-cli-occupied").into_owned()),
            );
        }
        let cli_card = card(
            &colors,
            subtle,
            None,
            cli_body.child(cli_buttons).child(self.agent_skill(l, cx)),
        );

        let rows = workspace_rows(&s, cx);
        let mut workspace_list = div().flex().flex_col();
        if rows.is_empty() {
            workspace_list = workspace_list.child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-mcp-no-workspaces").into_owned()),
            );
        }
        for (i, (key, name)) in rows.into_iter().enumerate() {
            let policy = s.mcp.workspaces.get(&key).cloned().unwrap_or_default();
            let mut block = div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_2)
                .py(metrics::SPACE_3)
                .when(i > 0, |d| {
                    d.border_t(metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                });
            for (suffix, label, field, on) in [
                (
                    "enabled",
                    "settings-mcp-ws-enabled",
                    McpWorkspaceField::Enabled,
                    policy.enabled,
                ),
                (
                    "writes",
                    "settings-mcp-ws-writes",
                    McpWorkspaceField::AllowWrites,
                    policy.allow_writes,
                ),
                (
                    "confirm",
                    "settings-mcp-ws-confirm",
                    McpWorkspaceField::ConfirmWrites,
                    policy.confirm_writes,
                ),
            ] {
                let key = key.clone();
                let el = self.wire(
                    switch(
                        format!("settings-mcp-ws-{i}-{suffix}"),
                        on,
                        &colors,
                        themes::parla_tokens(cx.theme()).switch_thumb,
                    )
                    .when(self.a11y, |el| {
                        el.a11y_switch(true, || l.format("parla", label, None).into_owned(), on)
                    }),
                    cx,
                    move |v, _, cx| {
                        let now = v
                            .settings(cx)
                            .mcp
                            .workspaces
                            .get(&key)
                            .cloned()
                            .unwrap_or_default();
                        let current = match field {
                            McpWorkspaceField::Enabled => now.enabled,
                            McpWorkspaceField::AllowWrites => now.allow_writes,
                            McpWorkspaceField::ConfirmWrites => now.confirm_writes,
                        };
                        v.apply(McpChange::Workspace(key.clone(), field, !current), cx)
                    },
                );
                if suffix == "enabled" {
                    block = block.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_4)
                            .child(components::workspace_badge_sized(
                                &name,
                                None,
                                metrics::LAYOUT_AVATAR_SM,
                                metrics::radius_full(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(metrics::font_size_sm())
                                    .child(name.clone()),
                            )
                            .child(el),
                    );
                } else {
                    block = block.child(settings_row(
                        l.format("parla", label, None).into_owned(),
                        None,
                        el,
                        &colors,
                        subtle,
                    ));
                }
            }
            workspace_list = workspace_list.child(block);
        }
        let workspaces_card = card(
            &colors,
            subtle,
            Some(t!(l, "settings-mcp-workspaces-title").into_owned()),
            workspace_list,
        );

        let kinds = mcp::server::tool_kinds();
        let read_tag = (status_colors.info_soft, status_colors.info);
        let write_tag = (tokens.signal_soft, tokens.signal_text);
        let mut tools_body = div().flex().flex_col();
        for (name, write) in kinds {
            let (label, (soft, text)) = if *write {
                (t!(l, "settings-mcp-tool-write").into_owned(), write_tag)
            } else {
                (t!(l, "settings-mcp-tool-read").into_owned(), read_tag)
            };
            let selector = format!("settings-mcp-tool-{name}");
            tools_body = tools_body.child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(metrics::text_rows(
                        metrics::layout_row_compact(),
                        &[metrics::font_size_xs()],
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(components::live_settings::code_font(cx))
                            .text_size(metrics::font_size_xs())
                            .child(name.clone()),
                    )
                    .child(tag(label, soft, text)),
            );
        }
        let tools_title = t!(l, "settings-mcp-tools-title", count = kinds.len()).into_owned();
        let tools_card = card(&colors, subtle, Some(tools_title), tools_body);

        let audit = {
            let el = compact(button(
                "settings-mcp-audit",
                t!(l, "settings-mcp-audit-open").into_owned(),
                ButtonKind::Secondary,
                true,
                &colors,
            ))
            .debug_selector(|| "settings-mcp-audit".into());
            on_activate_app(el, |window, cx| {
                window.dispatch_action(Box::new(crate::actions::OpenAuditLog), cx);
            })
        };
        let audit_card = card(
            &colors,
            subtle,
            Some(t!(l, "settings-mcp-audit-title").into_owned()),
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(subtle)
                        .child(t!(l, "settings-mcp-audit-desc").into_owned()),
                )
                // The newest entries inline (board Settings "AUDIT LOG").
                .children(self.mcp_recent.as_ref().map(|rows| {
                    components::audit_log::recent_table(
                        rows,
                        &super::host(cx).workspace_names(cx),
                        cx,
                    )
                }))
                .child(div().self_start().child(audit)),
        );

        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(metrics::SPACE_6)
                    .child(div().flex_1().child(Self::page_header(
                        t!(l, "settings-mcp-title").into_owned(),
                        Some(t!(l, "settings-mcp-subtitle").into_owned()),
                        &colors,
                    )))
                    .child(status)
                    .child(enabled),
            )
            .child(
                div()
                    .debug_selector(|| "settings-mcp-section-shared".into())
                    .child(Self::section(
                        l,
                        "settings-mcp-shared-title",
                        "settings-mcp-shared-desc",
                        div()
                            .flex()
                            .flex_col()
                            .gap(metrics::SPACE_5)
                            .child(workspaces_card)
                            .child(tools_card)
                            .child(audit_card),
                        false,
                        cx,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "settings-mcp-section-server".into())
                    .child(Self::section(
                        l,
                        "settings-mcp-server-title",
                        "settings-mcp-server-desc",
                        transport_card,
                        false,
                        cx,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "settings-mcp-section-cli".into())
                    .child(Self::section(
                        l,
                        "settings-mcp-cli-title",
                        "settings-mcp-cli-desc",
                        cli_card,
                        false,
                        cx,
                    )),
            )
            .pb(metrics::SPACE_8)
    }
}
