//! The sidebar's own sections and settings popover, for a workspace session:
//! custom sections live under `sidebar.sections` in the workspace's settings
//! file (`workspaces/<provider>/<id>.json`), the popover's options in
//! `settings.json` like the Appearance page. Both apply at once through the
//! settings reload. A provider that keeps sections too
//! (`Capabilities::sidebar_sections`) syncs with them both ways: its sections
//! are merged in on every connect, each edit here is sent to it, and its live
//! changes are applied to the file. Without the capability they stay local.

use std::collections::VecDeque;
use std::path::Path;

use components::{
    ChangeContext, RemoteCall, SectionJob, SectionMerge, SectionOp, SidebarOption,
    apply_section_change_with, apply_section_op, deleted_remote, mark_dirty,
    merge_remote_sections_with, resolve_job, section_jobs,
};
use domain::{ChatProvider, ConversationId, RemoteSectionId};
use gpui::Context;
use settings::{ChangedFile, ConfigPaths, CustomSection, WorkspaceKey};

use crate::session::WorkspaceSession;

/// The most section calls waiting at once; an edit past it is not queued (a
/// linked section stays `dirty`, a deleted one tombstoned, an unlinked one is
/// pushed: the next connect sends them all).
const QUEUE_MAX: usize = 128;

/// The one serial queue of a session's calls about sections: the jobs the
/// user's edits made, then a sync on connect. One call is in flight at a
/// time, so no call races another, and a job names local sections and finds
/// their provider ids when it runs.
#[derive(Default)]
pub(crate) struct SectionSync {
    queue: VecDeque<SectionJob>,
    /// The task that drains the queue is running.
    running: bool,
    /// A sync is wanted; any number of requests make one run.
    sync_wanted: bool,
    /// A create call is in flight: a live upsert of an unknown id is its echo.
    creating: bool,
    /// Local sections a job failed for since the last sync: not marked clean
    /// by a later success.
    failed: std::collections::HashSet<u32>,
}

enum SectionTask {
    Job(SectionJob),
    Sync,
}

/// What linking a created section to its local one found.
enum Linked {
    /// Linked; the conversations the local section holds.
    Held(Vec<String>),
    /// The local section was deleted meanwhile.
    Gone,
    /// Another local section already holds this id.
    Taken,
}

fn write_key(
    paths: &ConfigPaths,
    key: &WorkspaceKey,
    path: &[&str],
    json: &str,
) -> std::io::Result<bool> {
    let file = paths.workspace_file(key);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    settings::edit_file(&file, path, json)
}

/// Writes `sections` under `sidebar.sections` in the workspace's settings
/// file, creating the file and its folder when missing. False when the file
/// is not a JSON object (nothing is written).
pub fn write_sections(
    paths: &ConfigPaths,
    key: &WorkspaceKey,
    sections: &[CustomSection],
) -> std::io::Result<bool> {
    let json = serde_json::to_string(sections).map_err(std::io::Error::other)?;
    write_key(paths, key, &["sidebar", "sections"], &json)
}

/// Writes the provider ids of the sections deleted here and not yet confirmed
/// under `sidebar.deleted_sections`.
pub fn write_deleted(
    paths: &ConfigPaths,
    key: &WorkspaceKey,
    deleted: &[String],
) -> std::io::Result<bool> {
    let json = serde_json::to_string(deleted).map_err(std::io::Error::other)?;
    write_key(paths, key, &["sidebar", "deleted_sections"], &json)
}

/// The deleted sections the workspace's own file still waits to delete on the
/// provider (none when it sets none or cannot be read).
pub fn workspace_deleted(paths: &ConfigPaths, key: &WorkspaceKey) -> Vec<String> {
    settings::layer_value(&paths.workspace_file(key), &["sidebar", "deleted_sections"])
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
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
    /// same id opens unfolded. With a provider that keeps sections, the edit
    /// is queued for it: a linked section it touched is marked `dirty` until
    /// the provider accepted it, a deleted one is remembered until it did.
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
        let synced = self.provider.capabilities().sidebar_sections;
        let mut jobs = Vec::new();
        if synced {
            mark_dirty(&before, &mut sections, &op);
            if let Some(remote) = deleted_remote(&before, &op) {
                let mut gone = workspace_deleted(&paths, &key);
                if !gone.contains(&remote) {
                    gone.push(remote);
                    write_deleted(&paths, &key, &gone).ok();
                }
            }
            jobs = section_jobs(&before, &sections, &op);
        }
        if save_sections(&paths, &key, &sections, cx) && !jobs.is_empty() {
            for job in jobs {
                if self.sections_sync.queue.len() >= QUEUE_MAX {
                    crate::log::error("sidebar sections: too many calls waiting, sent on connect");
                    break;
                }
                self.sections_sync.queue.push_back(job);
            }
            self.pump_sections(cx);
        }
    }

    /// Runs the queue (one task, if none runs): each job in order, then a
    /// wanted sync. A failure is logged; the local state keeps the edit
    /// (`dirty`, a tombstone, an unlinked section) for the next sync.
    fn pump_sections(&mut self, cx: &mut Context<Self>) {
        let q = &mut self.sections_sync;
        if q.running || (q.queue.is_empty() && !q.sync_wanted) {
            return;
        }
        q.running = true;
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(next) = this.update(cx, |s, _| s.next_section_task()) else {
                    return;
                };
                match next {
                    None => return,
                    Some(SectionTask::Job(job)) => run_job(&p, &this, cx, job).await,
                    Some(SectionTask::Sync) => run_sync(&p, &this, cx).await,
                }
            }
        })
        .detach();
    }

    fn next_section_task(&mut self) -> Option<SectionTask> {
        let q = &mut self.sections_sync;
        if let Some(job) = q.queue.pop_front() {
            return Some(SectionTask::Job(job));
        }
        if q.sync_wanted {
            q.sync_wanted = false;
            return Some(SectionTask::Sync);
        }
        q.running = false;
        None
    }

    /// Asks for a sync with the provider's sections; runs behind the queued
    /// edits, and any number of requests while one waits or runs make one
    /// more run. Done on every connect; does nothing without the capability.
    pub(crate) fn sync_sections(&mut self, cx: &mut Context<Self>) {
        if !self.provider.capabilities().sidebar_sections {
            return;
        }
        self.sections_sync.sync_wanted = true;
        self.pump_sections(cx);
    }

    /// The call `job` stands for as the file holds the sections now; a
    /// create marks one in flight.
    fn resolve_section_job(
        &mut self,
        job: &SectionJob,
        cx: &mut Context<Self>,
    ) -> Option<RemoteCall> {
        let paths = crate::app_state::config_paths(cx)?;
        let key = self.state().workspace.clone();
        let call = resolve_job(&workspace_sections(&paths, &key), job)?;
        if matches!(call, RemoteCall::Create { .. }) {
            self.sections_sync.creating = true;
        }
        Some(call)
    }

    /// Bookkeeping after `job` ran: a success clears what it kept (the
    /// `dirty` mark when nothing else about the section waits or failed, the
    /// remembered delete), a failure keeps it.
    fn section_job_done(&mut self, job: &SectionJob, ok: bool, cx: &mut Context<Self>) {
        let locals: Vec<u32> = match job {
            SectionJob::Rename { local } | SectionJob::Move { local } => vec![*local],
            SectionJob::MoveConversation { from, to, .. } => {
                from.iter().chain(to.iter()).copied().collect()
            }
            SectionJob::Create { .. } | SectionJob::Delete { .. } => Vec::new(),
        };
        if !ok {
            self.sections_sync.failed.extend(locals);
            return;
        }
        if let SectionJob::Delete { remote } = job {
            self.clear_deleted(remote, cx);
        }
        for local in locals {
            if !self.sections_sync.failed.contains(&local)
                && !self.sections_sync.queue.iter().any(|j| j.touches(local))
            {
                self.mark_clean(local, cx);
            }
        }
    }

    fn mark_clean(&mut self, local: u32, cx: &mut Context<Self>) {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let mut sections = workspace_sections(&paths, &key);
        if let Some(s) = sections.iter_mut().find(|s| s.id == local && s.dirty) {
            s.dirty = false;
            save_sections(&paths, &key, &sections, cx);
        }
    }

    fn add_deleted(&mut self, remote: &str, cx: &mut Context<Self>) {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let mut gone = workspace_deleted(&paths, &key);
        if !gone.iter().any(|d| d == remote) {
            gone.push(remote.to_string());
            write_deleted(&paths, &key, &gone).ok();
        }
    }

    fn clear_deleted(&mut self, remote: &str, cx: &mut Context<Self>) {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return;
        };
        let key = self.state().workspace.clone();
        let mut gone = workspace_deleted(&paths, &key);
        let n = gone.len();
        gone.retain(|d| d != remote);
        if gone.len() != n {
            write_deleted(&paths, &key, &gone).ok();
        }
    }

    /// Merges the provider's `remote` sections into the file (the provider
    /// wins, except for what was edited here and not sent) and answers what
    /// is left to send.
    fn merge_sections(
        &mut self,
        remote: &[domain::RemoteSection],
        cx: &mut Context<Self>,
    ) -> Option<SectionMerge> {
        let paths = crate::app_state::config_paths(cx)?;
        let key = self.state().workspace.clone();
        let before = workspace_sections(&paths, &key);
        let deleted = workspace_deleted(&paths, &key);
        let merged = merge_remote_sections_with(&before, remote, &deleted);
        if merged.deleted != deleted {
            write_deleted(&paths, &key, &merged.deleted).ok();
        }
        if merged.sections != before {
            self.forget_gone_folds(&before, &merged.sections, cx);
            save_sections(&paths, &key, &merged.sections, cx);
        }
        Some(merged)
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
        let deleted = workspace_deleted(&paths, &key);
        if let domain::SectionChange::Deleted { id } = change {
            // The provider confirms a delete made here.
            self.clear_deleted(&id.0, cx);
        }
        let before = workspace_sections(&paths, &key);
        let mut sections = before.clone();
        let ctx = ChangeContext {
            deleted: &deleted,
            create_pending: self.sections_sync.creating,
        };
        if apply_section_change_with(&mut sections, change, ctx) {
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

/// Sends one call that is not a create.
async fn send_call(
    p: &std::sync::Arc<dyn ChatProvider>,
    call: RemoteCall,
) -> Result<(), domain::ProviderError> {
    match call {
        RemoteCall::Create { .. } => Ok(()),
        RemoteCall::Rename { id, name } => p.rename_section(&RemoteSectionId(id), &name).await,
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
    }
}

/// Runs one queued job: finds its section and provider id as they are now,
/// sends the call, and records the outcome.
async fn run_job(
    p: &std::sync::Arc<dyn ChatProvider>,
    this: &gpui::WeakEntity<WorkspaceSession>,
    cx: &mut gpui::AsyncApp,
    job: SectionJob,
) {
    let Ok(call) = this.update(cx, |s, cx| s.resolve_section_job(&job, cx)) else {
        return;
    };
    let Some(call) = call else {
        return;
    };
    let sent = match call {
        RemoteCall::Create {
            local,
            name,
            before,
        } => {
            let before = before.map(RemoteSectionId);
            match p.create_section(&name, before.as_ref()).await {
                // The conversations moved in meanwhile have jobs queued.
                Ok(id) => link_and_fill(p, this, cx, local, id, false).await,
                Err(e) => {
                    this.update(cx, |s, _| s.sections_sync.creating = false)
                        .ok();
                    Err(e)
                }
            }
        }
        other => send_call(p, other).await,
    };
    if let Err(e) = &sent {
        crate::log::error(&format!("sidebar sections: the provider refused: {e}"));
    }
    this.update(cx, |s, cx| s.section_job_done(&job, sent.is_ok(), cx))
        .ok();
}

/// Reads the provider's sections, merges them into the file and sends what
/// only exists here: the deletes made offline, the edits of linked sections
/// made offline, the sections never created there.
async fn run_sync(
    p: &std::sync::Arc<dyn ChatProvider>,
    this: &gpui::WeakEntity<WorkspaceSession>,
    cx: &mut gpui::AsyncApp,
) {
    this.update(cx, |s, _| s.sections_sync.failed.clear()).ok();
    let remote = match p.sidebar_sections().await {
        Ok(r) => r,
        Err(e) => {
            crate::log::error(&format!("sidebar sections: cannot read: {e}"));
            return;
        }
    };
    let Ok(Some(plan)) = this.update(cx, |s, cx| s.merge_sections(&remote, cx)) else {
        return;
    };
    for id in plan.deletes {
        match p.delete_section(&RemoteSectionId(id.clone())).await {
            Ok(()) => {
                this.update(cx, |s, cx| s.clear_deleted(&id, cx)).ok();
            }
            Err(e) => crate::log::error(&format!("sidebar sections: delete failed: {e}")),
        }
    }
    for dirty in plan.dirty_pushes {
        let mut sent = Ok(());
        for call in dirty.calls {
            sent = send_call(p, call).await;
            if sent.is_err() {
                break;
            }
        }
        match sent {
            Ok(()) => {
                this.update(cx, |s, cx| s.mark_clean(dirty.local, cx)).ok();
            }
            Err(e) => crate::log::error(&format!("sidebar sections: push failed: {e}")),
        }
    }
    for push in plan.pushes {
        this.update(cx, |s, _| s.sections_sync.creating = true).ok();
        let sent = match p.create_section(&push.name, None).await {
            // The conversations travel with the link (`link_and_fill` reads
            // what the section holds by then).
            Ok(id) => link_and_fill(p, this, cx, push.local, id, true).await,
            Err(e) => {
                this.update(cx, |s, _| s.sections_sync.creating = false)
                    .ok();
                Err(e)
            }
        };
        if let Err(e) = sent {
            crate::log::error(&format!("sidebar sections: push failed: {e}"));
        }
    }
}

/// Links local section `local` to the provider's `id` in the file. With
/// `fill`, then puts the conversations the section holds by now in it there
/// (edits made while the create was in flight). When the section was deleted
/// meanwhile the new section is deleted again, and remembered until the
/// provider confirms, so its echo does not bring it back.
async fn link_and_fill(
    p: &std::sync::Arc<dyn ChatProvider>,
    this: &gpui::WeakEntity<WorkspaceSession>,
    cx: &mut gpui::AsyncApp,
    local: u32,
    id: RemoteSectionId,
    fill: bool,
) -> Result<(), domain::ProviderError> {
    let Ok(linked) = this.update(cx, |s, cx| {
        s.sections_sync.creating = false;
        let linked = s.link_section(local, &id, cx);
        if matches!(linked, Linked::Gone) {
            s.add_deleted(&id.0, cx);
        }
        linked
    }) else {
        return Ok(());
    };
    match linked {
        Linked::Held(held) if fill => {
            for c in held {
                p.move_section_conversation(&ConversationId(c.as_str().into()), None, Some(&id))
                    .await?;
            }
            Ok(())
        }
        Linked::Held(_) | Linked::Taken => Ok(()),
        Linked::Gone => {
            p.delete_section(&id).await?;
            this.update(cx, |s, cx| s.clear_deleted(&id.0, cx)).ok();
            Ok(())
        }
    }
}

impl WorkspaceSession {
    /// Sets the provider id on local section `local`.
    fn link_section(&mut self, local: u32, id: &RemoteSectionId, cx: &mut Context<Self>) -> Linked {
        let Some(paths) = crate::app_state::config_paths(cx) else {
            return Linked::Taken;
        };
        let key = self.state().workspace.clone();
        let mut sections = workspace_sections(&paths, &key);
        if sections
            .iter()
            .any(|s| s.id != local && s.remote.as_deref() == Some(id.0.as_str()))
        {
            return Linked::Taken;
        }
        let Some(s) = sections.iter_mut().find(|s| s.id == local) else {
            return Linked::Gone;
        };
        s.remote = Some(id.0.clone());
        let held = s.conversations.clone();
        save_sections(&paths, &key, &sections, cx);
        Linked::Held(held)
    }
}

/// The sections the workspace's own file holds (none when it sets none or
/// cannot be read).
pub fn workspace_sections(paths: &ConfigPaths, key: &WorkspaceKey) -> Vec<CustomSection> {
    settings::layer_value(&paths.workspace_file(key), &["sidebar", "sections"])
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}
