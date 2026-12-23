//! The workspace picker's state, shared by every app: rows, ticks and per-row
//! progress while workspaces are added, plus the view-ready rows and labels an
//! app shows (localized text from the core `i18n` catalog). No UI toolkit here,
//! so desktop (GPUI) and mobile (UniFFI) render the same model.

use std::collections::BTreeSet;

use crate::{AddState, WorkspaceChoice};

/// What the picker is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Choosing,
    Adding,
}

/// The picker's state: rows, ticks and progress. No GPUI here, so it can be
/// tested on its own.
pub struct WorkspacePickerModel {
    workspaces: Vec<WorkspaceChoice>,
    selected: Vec<bool>,
    states: Vec<AddState>,
    phase: Phase,
}

impl WorkspacePickerModel {
    /// Rows for `workspaces`; every workspace that is not already added and
    /// not signed out starts ticked.
    pub fn new(workspaces: Vec<WorkspaceChoice>) -> Self {
        let selected = workspaces
            .iter()
            .map(|w| !w.added && !w.signed_out)
            .collect();
        let states = vec![AddState::Waiting; workspaces.len()];
        Self {
            workspaces,
            selected,
            states,
            phase: Phase::Choosing,
        }
    }

    pub fn workspaces(&self) -> &[WorkspaceChoice] {
        &self.workspaces
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.workspaces.iter().position(|w| w.id == id)
    }

    /// Whether the row can be ticked: a workspace already in Parla cannot, unless
    /// it needs the user to sign in, so the user can finish it through the add.
    pub fn selectable(&self, id: &str) -> bool {
        self.index(id)
            .is_some_and(|i| !self.workspaces[i].added || self.workspaces[i].needs_sign_in)
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.index(id).is_some_and(|i| self.selected[i])
    }

    pub fn set_selected(&mut self, id: &str, on: bool) {
        if let Some(i) = self.index(id).filter(|_| self.selectable(id)) {
            self.selected[i] = on;
        }
    }

    pub fn toggle(&mut self, id: &str) {
        let on = !self.is_selected(id);
        self.set_selected(id, on);
    }

    pub fn selected_ids(&self) -> Vec<String> {
        self.workspaces
            .iter()
            .zip(&self.selected)
            .filter(|(_, on)| **on)
            .map(|(w, _)| w.id.clone())
            .collect()
    }

    /// Starts adding the ticked workspaces and returns their ids. While
    /// choosing, every ticked row goes to [`AddState::Waiting`].
    pub fn begin_add(&mut self) -> Vec<String> {
        if self.phase != Phase::Choosing {
            return Vec::new();
        }
        let ids = self.selected_ids();
        if ids.is_empty() {
            return ids;
        }
        for (w, on) in self.workspaces.iter().zip(&self.selected) {
            if *on && let Some(i) = self.index(&w.id) {
                self.states[i] = AddState::Waiting;
            }
        }
        self.phase = Phase::Adding;
        ids
    }

    /// Records one row's progress. Ignored unless adding and the row is ticked.
    pub fn progress(&mut self, id: &str, state: AddState) {
        if self.phase != Phase::Adding {
            return;
        }
        if let Some(i) = self.index(id).filter(|i| self.selected[*i]) {
            self.states[i] = state;
        }
    }

    /// Name of the workspace that waits for the user to sign in, if any.
    pub fn needs_user(&self) -> Option<&str> {
        self.workspaces
            .iter()
            .zip(&self.states)
            .find(|(_, s)| **s == AddState::NeedsUser)
            .map(|(w, _)| w.name.as_str())
    }

    /// Marks the workspace waiting for the user as skipped. Returns whether
    /// there was one.
    pub fn skip_waiting(&mut self) -> bool {
        if self.phase != Phase::Adding {
            return false;
        }
        match self.states.iter_mut().find(|s| **s == AddState::NeedsUser) {
            Some(s) => {
                *s = AddState::Skipped;
                true
            }
            None => false,
        }
    }

    /// Whether any ticked row ended without being added.
    pub fn has_unfinished(&self) -> bool {
        self.selected
            .iter()
            .zip(&self.states)
            .any(|(on, s)| *on && *s != AddState::Done)
    }

    pub fn state(&self, id: &str) -> Option<AddState> {
        self.index(id).map(|i| self.states[i])
    }

    /// Marks an added workspace as being refreshed in the background.
    pub fn set_updating(&mut self, id: &str, updating: bool) {
        if let Some(i) = self.index(id) {
            self.workspaces[i].updating = updating;
        }
    }

    /// The background refresh captured this added workspace.
    pub fn refresh_updated(&mut self, id: &str) {
        if let Some(i) = self.index(id) {
            self.workspaces[i].updating = false;
            self.workspaces[i].update_error = false;
            self.workspaces[i].needs_sign_in = false;
            // Listed before the refresh; its session is back now.
            self.workspaces[i].signed_out = false;
            self.workspaces[i].updated = true;
        }
    }

    /// The background refresh needs the user to sign in to this workspace.
    pub fn refresh_needs_user(&mut self, id: &str) {
        if let Some(i) = self.index(id) {
            self.workspaces[i].updating = false;
            self.workspaces[i].update_error = false;
            self.workspaces[i].updated = false;
            self.workspaces[i].needs_sign_in = true;
        }
    }

    /// The background refresh failed for this added workspace.
    pub fn refresh_failed(&mut self, id: &str) {
        if let Some(i) = self.index(id) {
            self.workspaces[i].updating = false;
            self.workspaces[i].needs_sign_in = false;
            self.workspaces[i].update_error = true;
        }
    }

    /// Ends a run: `added` are done, and any other ticked row that did not
    /// finish (the run stopped early) is failed. Back to choosing.
    pub fn finish_add(&mut self, added: &[String]) {
        if self.phase != Phase::Adding {
            return;
        }
        let added: BTreeSet<&String> = added.iter().collect();
        for (i, on) in self.selected.iter().enumerate() {
            if !*on {
                continue;
            }
            if added.contains(&self.workspaces[i].id) {
                self.states[i] = AddState::Done;
                self.workspaces[i].needs_sign_in = false;
                self.workspaces[i].update_error = false;
                self.workspaces[i].signed_out = false;
                self.workspaces[i].updated = true;
            } else if !matches!(
                self.states[i],
                AddState::Done | AddState::Failed | AddState::Skipped
            ) {
                self.states[i] = AddState::Failed;
            }
        }
        self.phase = Phase::Choosing;
    }
}

/// One row ready to show: localized text, the tick and whether it can change.
/// Apps render it as is and count nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRow {
    /// Provider workspace id (never a secret).
    pub id: String,
    pub name: String,
    /// Subdomain, shown under the name.
    pub domain: String,
    /// Two letters for a tile when the workspace has no icon.
    pub initials: String,
    /// "SSO", "2FA", "signed out", in the language asked for.
    pub badges: Vec<String>,
    /// The row's state line ("Updated", "Signing in", "Already added"...).
    pub status: Option<String>,
    /// The status is a failure (show it as an error).
    pub status_is_error: bool,
    pub selected: bool,
    /// The tick can change (not while adding, never for an added row).
    pub enabled: bool,
    /// Progress of the current add run for this row.
    pub add_state: AddState,
}

pub fn text(l: &i18n::Localizer, id: &str) -> String {
    l.format("i18n", id, None).into_owned()
}

impl WorkspacePickerModel {
    /// The row state line: the add progress while adding, otherwise the
    /// background refresh outcome. `None` for a plain row.
    fn status_text(&self, i: usize, l: &i18n::Localizer) -> Option<String> {
        let w = &self.workspaces[i];
        if self.phase == Phase::Adding {
            return Some(match self.states[i] {
                AddState::Waiting => text(l, "signin-picker-state-waiting"),
                AddState::SigningIn => text(l, "signin-picker-state-signing-in"),
                AddState::Done => text(l, "signin-picker-state-done"),
                AddState::NeedsUser => text(l, "signin-picker-state-needs-user"),
                AddState::Failed => text(l, "signin-picker-state-failed"),
                AddState::Skipped => text(l, "signin-picker-state-skipped"),
            });
        }
        if w.updating {
            Some(text(l, "signin-picker-updating"))
        } else if w.needs_sign_in {
            Some(text(l, "signin-picker-state-needs-user"))
        } else if w.update_error {
            Some(text(l, "signin-picker-state-failed"))
        } else if w.updated {
            Some(text(l, "signin-picker-updated"))
        } else {
            None
        }
    }

    /// The localized state line of the row `id` (what the desktop list shows
    /// beside it); an added workspace with no other state has none (the
    /// "Already added" chip is [`added_text`]).
    pub fn row_status(&self, id: &str, l: &i18n::Localizer) -> Option<String> {
        self.index(id).and_then(|i| self.status_text(i, l))
    }

    /// Every row as the apps show it, in order. An added workspace with no
    /// other state reads "Already added".
    pub fn rows(&self, l: &i18n::Localizer) -> Vec<PickerRow> {
        let adding = self.phase == Phase::Adding;
        (0..self.workspaces.len())
            .map(|i| {
                let w = &self.workspaces[i];
                let mut badges = Vec::new();
                if w.sso {
                    badges.push(text(l, "signin-picker-sso"));
                }
                if w.two_factor {
                    badges.push(text(l, "signin-picker-2fa"));
                }
                if w.signed_out {
                    badges.push(text(l, "signin-picker-signed-out"));
                }
                let status = self
                    .status_text(i, l)
                    .or_else(|| (w.added && !w.needs_sign_in).then(|| added_text(l)));
                let status_is_error =
                    self.states[i] == AddState::Failed || (!adding && w.update_error);
                PickerRow {
                    id: w.id.clone(),
                    name: w.name.clone(),
                    domain: w.domain.clone(),
                    initials: crate::provider_initials(&w.name),
                    badges,
                    status,
                    status_is_error,
                    selected: self.selected[i],
                    enabled: !adding && self.selectable(&w.id),
                    add_state: self.states[i],
                }
            })
            .collect()
    }

    /// Whether an add can start: choosing, with at least one row ticked.
    pub fn can_confirm(&self) -> bool {
        self.phase == Phase::Choosing && self.selected.iter().any(|on| *on)
    }

    /// "Add 2 workspaces" for the ticked rows.
    pub fn confirm_label(&self, l: &i18n::Localizer) -> String {
        let count = self.selected.iter().filter(|on| **on).count();
        let mut args = i18n::FluentArgs::new();
        args.set("count", count as f64);
        l.format("i18n", "signin-picker-add", Some(&args))
            .into_owned()
    }
}

/// "Already added".
pub fn added_text(l: &i18n::Localizer) -> String {
    text(l, "signin-picker-added")
}

/// "Cancel".
pub fn cancel_label(l: &i18n::Localizer) -> String {
    text(l, "signin-picker-cancel")
}

/// "Skip": leave the workspace that waits for the user and go on.
pub fn skip_label(l: &i18n::Localizer) -> String {
    text(l, "signin-picker-skip")
}

/// "Close": finish after a partial add.
pub fn close_label(l: &i18n::Localizer) -> String {
    text(l, "signin-picker-close")
}

/// "No workspace could be added."
pub fn nothing_added_text(l: &i18n::Localizer) -> String {
    text(l, "signin-picker-nothing-added")
}
