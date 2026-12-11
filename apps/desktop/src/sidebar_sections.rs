//! The sidebar's own sections and settings popover, for a workspace session:
//! custom sections live under `sidebar.sections` in the workspace's settings
//! file (`workspaces/<provider>/<id>.json`), the popover's options in
//! `settings.json` like the Appearance page. Both apply at once through the
//! settings reload. A provider that keeps sections too
//! (`Capabilities::sidebar_sections`) syncs with them both ways: its sections
//! are merged in on every connect, each edit here is sent to it, and its live
//! changes are applied to the file. Without the capability they stay local.

use std::path::Path;

use components::{
    RemoteCall, SectionOp, SectionPush, SidebarOption, apply_section_change, apply_section_op,
    merge_remote_sections, remote_calls,
};
use domain::{ChatProvider, ConversationId, RemoteSectionId};
use gpui::Context;
use settings::{ChangedFile, ConfigPaths, CustomSection, WorkspaceKey};

use crate::session::WorkspaceSession;

/// Writes `sections` under `sidebar.sections` in the workspace's settings
/// file, creating the file and its folder when missing. False when the file
/// is not a JSON object (nothing is written).
pub fn write_sections(
    paths: &ConfigPaths,
    key: &WorkspaceKey,
    sections: &[CustomSection],
) -> std::io::Result<bool> {
    let file = paths.workspace_file(key);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string(sections).map_err(std::io::Error::other)?;
    settings::edit_file(&file, &["sidebar", "sections"], &json)
}

fn json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

/// The key path and value a popover option writes in `settings.json`.
pub fn option_edit(option: SidebarOption) -> (&'static [&'static str], String) {
    match option {
        SidebarOption::ShowUnreads(on) => (&["sidebar", "show_unreads_section"], json(&on)),
        SidebarOption::Sort(sort) => (&["sidebar", "sort"], json(&sort)),
        SidebarOption::Density(d) => (&["density"], json(&d)),
    }
}

fn write_option(file: &Path, option: SidebarOption) -> std::io::Result<bool> {
    let (path, value) = option_edit(option);
    settings::edit_file(file, path, &value)
}

impl WorkspaceSession {
    /// The user's own sections of this workspace, in order: id and name.
    pub fn custom_sections(&self, cx: &gpui::App) -> Vec<(u32, String)> {
        self.settings(cx)
            .sidebar
            .sections
            .iter()
            .map(|s| (s.id, s.name.clone()))
            .collect()
    }

    /// The custom section holding `conversation`, if any.
    pub fn section_of(&self, conversation: &domain::ConversationId, cx: &gpui::App) -> Option<u32> {
        components::section_of(&self.settings(cx).sidebar.sections, &conversation.0)
    }

    /// Applies a section edit and saves it in the workspace's file; the
    /// reload shows it. Starts from that file's own sections only, so
    /// sections set in `settings.json` are never copied into it. A deleted
    /// section's folded state goes with it, so a later section that gets the
    /// same id opens unfolded.
    pub fn section_op_now(&mut self, op: SectionOp, cx: &mut Context<Self>) {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let deleted = match op {
            SectionOp::Delete { id } => Some(id),
            _ => None,
        };
        let before = workspace_sections(&paths, &key);
        let mut sections = before.clone();
        if !apply_section_op(&mut sections, op.clone()) {
            return;
        }
        if let Some(id) = deleted {
            self.forget_section_fold(id, cx);
        }
        // The provider's calls are worked out from the edit, sent once it is
        // saved; a failure leaves the local edit (the next connect merges).
        let calls = if self.provider.capabilities().sidebar_sections {
            remote_calls(&before, &sections, &op)
        } else {
            Vec::new()
        };
        if save_sections(&paths, &key, &sections, cx) && !calls.is_empty() {
            self.send_section_calls(calls, cx);
        }
    }

    /// Sends the calls that mirror a local edit, one after the other.
    fn send_section_calls(&mut self, calls: Vec<RemoteCall>, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            for call in calls {
                let sent = match call {
                    RemoteCall::Create {
                        local,
                        name,
                        before,
                    } => {
                        let before = before.map(RemoteSectionId);
                        match p.create_section(&name, before.as_ref()).await {
                            Ok(id) => link_and_fill(&p, &this, cx, local, id).await,
                            Err(e) => Err(e),
                        }
                    }
                    RemoteCall::Rename { id, name } => {
                        p.rename_section(&RemoteSectionId(id), &name).await
                    }
                    RemoteCall::Move { id, before } => {
                        let before = before.map(RemoteSectionId);
                        p.move_section(&RemoteSectionId(id), before.as_ref()).await
                    }
                    RemoteCall::Delete { id } => p.delete_section(&RemoteSectionId(id)).await,
                    RemoteCall::MoveConversation {
                        conversation,
                        from,
                        to,
                    } => {
                        let (from, to) = (from.map(RemoteSectionId), to.map(RemoteSectionId));
                        p.move_section_conversation(
                            &ConversationId(conversation.as_str().into()),
                            from.as_ref(),
                            to.as_ref(),
                        )
                        .await
                    }
                };
                if let Err(e) = sent {
                    crate::log::error(&format!("sidebar sections: the provider refused: {e}"));
                }
            }
        })
        .detach();
    }

    /// Reads the provider's sections, merges them into the workspace file
    /// (the provider wins) and sends what only exists here. Run on every
    /// connect; does nothing without the capability.
    pub(crate) fn sync_sections(&mut self, cx: &mut Context<Self>) {
        if !self.provider.capabilities().sidebar_sections {
            return;
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let remote = match p.sidebar_sections().await {
                Ok(r) => r,
                Err(e) => {
                    crate::log::error(&format!("sidebar sections: cannot read: {e}"));
                    return;
                }
            };
            let Ok(pushes) = this.update(cx, |s, cx| s.merge_sections(&remote, cx)) else {
                return;
            };
            // The conversations travel with the link (`link_and_fill` reads
            // what the section holds by then).
            for SectionPush { local, name, .. } in pushes {
                let sent = match p.create_section(&name, None).await {
                    Ok(id) => link_and_fill(&p, &this, cx, local, id).await,
                    Err(e) => Err(e),
                };
                if let Err(e) = sent {
                    crate::log::error(&format!("sidebar sections: push failed: {e}"));
                }
            }
        })
        .detach();
    }

    /// Merges the provider's `remote` sections into the file; the sections
    /// only local are returned to be pushed.
    fn merge_sections(
        &mut self,
        remote: &[domain::RemoteSection],
        cx: &mut Context<Self>,
    ) -> Vec<SectionPush> {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return Vec::new();
        };
        let key = self.state().workspace.clone();
        let before = workspace_sections(&paths, &key);
        let merged = merge_remote_sections(&before, remote);
        if merged.sections != before {
            self.forget_gone_folds(&before, &merged.sections, cx);
            save_sections(&paths, &key, &merged.sections, cx);
        }
        merged.pushes
    }

    /// Applies one live change of the provider's sections to the file.
    pub(crate) fn apply_remote_section_change(
        &mut self,
        change: &domain::SectionChange,
        cx: &mut Context<Self>,
    ) {
        if !self.provider.capabilities().sidebar_sections {
            return;
        }
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let before = workspace_sections(&paths, &key);
        let mut sections = before.clone();
        if apply_section_change(&mut sections, change) {
            self.forget_gone_folds(&before, &sections, cx);
            save_sections(&paths, &key, &sections, cx);
        }
    }

    /// Forgets the folded state of sections `after` no longer has.
    fn forget_gone_folds(
        &mut self,
        before: &[CustomSection],
        after: &[CustomSection],
        cx: &mut Context<Self>,
    ) {
        for s in before {
            if !after.iter().any(|a| a.id == s.id) {
                self.forget_section_fold(s.id, cx);
            }
        }
    }

    /// The popover's show Unreads and sort as this workspace uses them (its
    /// own file over `settings.json`).
    pub fn sidebar_options(&self, cx: &gpui::App) -> (bool, settings::SidebarSort) {
        let s = &self.settings(cx).sidebar;
        (s.show_unreads_section, s.sort)
    }

    /// Saves a popover option where it takes effect: the workspace's file
    /// when that file sets the key, else `settings.json` (density is always
    /// app-wide); the reload applies it.
    pub fn sidebar_option_now(&mut self, option: SidebarOption, cx: &mut Context<Self>) {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let ws_file = paths.workspace_file(&key);
        let (path, _) = option_edit(option);
        let in_workspace = !matches!(option, SidebarOption::Density(_))
            && settings::layer_value(&ws_file, path).is_some();
        let (file, changed) = if in_workspace {
            (ws_file, ChangedFile::Workspace(key))
        } else {
            (paths.settings.clone(), ChangedFile::Settings)
        };
        match write_option(&file, option) {
            Ok(true) => cx.defer(move |cx| crate::app_state::handle_change(cx, changed)),
            Ok(false) => crate::log::error("sidebar settings: the settings file is not an object"),
            Err(e) => crate::log::error(&format!("sidebar settings: cannot write: {e}")),
        }
    }
}

/// Writes `sections` to the workspace's file and reloads the settings (outside
/// this session's update, so every view is notified). False when nothing was
/// written.
fn save_sections(
    paths: &ConfigPaths,
    key: &WorkspaceKey,
    sections: &[CustomSection],
    cx: &mut gpui::App,
) -> bool {
    match write_sections(paths, key, sections) {
        Ok(true) => {
            let key = key.clone();
            cx.defer(move |cx| crate::app_state::handle_change(cx, ChangedFile::Workspace(key)));
            true
        }
        Ok(false) => {
            crate::log::error("sidebar sections: the workspace file is not an object");
            false
        }
        Err(e) => {
            crate::log::error(&format!("sidebar sections: cannot write: {e}"));
            false
        }
    }
}

/// Links local section `local` to the provider's `id` in the file, then puts
/// the conversations the section holds by now in it there (edits made while
/// the create was in flight).
async fn link_and_fill(
    p: &std::sync::Arc<dyn ChatProvider>,
    this: &gpui::WeakEntity<WorkspaceSession>,
    cx: &mut gpui::AsyncApp,
    local: u32,
    id: RemoteSectionId,
) -> Result<(), domain::ProviderError> {
    let held = this
        .update(cx, |s, cx| s.link_section(local, &id, cx))
        .ok()
        .flatten()
        .unwrap_or_default();
    for c in held {
        p.move_section_conversation(&ConversationId(c.as_str().into()), None, Some(&id))
            .await?;
    }
    Ok(())
}

impl WorkspaceSession {
    /// Sets the provider id on local section `local`; its conversations.
    /// None when the section is gone (deleted meanwhile).
    fn link_section(
        &mut self,
        local: u32,
        id: &RemoteSectionId,
        cx: &mut Context<Self>,
    ) -> Option<Vec<String>> {
        let paths = crate::app_state::config_paths(cx)?;
        let key = self.state().workspace.clone();
        let mut sections = workspace_sections(&paths, &key);
        let s = sections.iter_mut().find(|s| s.id == local)?;
        s.remote = Some(id.0.clone());
        let held = s.conversations.clone();
        save_sections(&paths, &key, &sections, cx);
        Some(held)
    }
}

/// The sections the workspace's own file holds (none when it sets none or
/// cannot be read).
pub fn workspace_sections(paths: &ConfigPaths, key: &WorkspaceKey) -> Vec<CustomSection> {
    settings::layer_value(&paths.workspace_file(key), &["sidebar", "sections"])
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}
