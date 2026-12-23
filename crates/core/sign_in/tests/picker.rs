//! The workspace picker's state: which rows start ticked, what can be ticked,
//! how each row's progress is tracked while workspaces are added, and the
//! view-ready rows and labels apps show.

use sign_in::picker::{Phase, WorkspacePickerModel};
use sign_in::{AddState, WorkspaceChoice};

fn choice(
    id: &str,
    added: bool,
    signed_out: bool,
    sso: bool,
    two_factor: bool,
    needs_sign_in: bool,
) -> WorkspaceChoice {
    WorkspaceChoice {
        id: id.into(),
        name: format!("{id} Workspace"),
        domain: format!("{id}.example"),
        icon: None,
        sso,
        two_factor,
        signed_out,
        added,
        updated: false,
        updating: false,
        update_error: false,
        needs_sign_in,
    }
}

fn model() -> WorkspacePickerModel {
    WorkspacePickerModel::new(vec![
        choice("T1", false, false, false, false, false),
        choice("T2", true, false, false, false, false),
        choice("T3", false, true, false, false, false),
        choice("T4", false, false, true, true, false),
    ])
}

#[test]
fn starts_with_the_workspaces_that_are_not_added_and_not_signed_out() {
    let m = model();
    assert_eq!(m.selected_ids(), ["T1", "T4"]);
    assert!(m.is_selected("T1"));
    assert!(!m.is_selected("T2"));
    assert!(!m.is_selected("T3"));
    assert_eq!(m.phase(), Phase::Choosing);
}

#[test]
fn an_added_workspace_cannot_be_ticked_but_the_others_can() {
    let mut m = model();
    m.toggle("T2");
    assert!(!m.is_selected("T2"), "an added workspace stays unticked");
    assert!(!m.selectable("T2"));
    m.toggle("T3");
    assert!(m.is_selected("T3"));
    m.toggle("T3");
    assert!(!m.is_selected("T3"));
}

#[test]
fn add_starts_only_the_ticked_rows_and_tracks_each_state() {
    let mut m = model();
    assert_eq!(m.begin_add(), ["T1", "T4"]);
    assert_eq!(m.phase(), Phase::Adding);
    assert_eq!(m.state("T1"), Some(AddState::Waiting));
    assert_eq!(m.state("T4"), Some(AddState::Waiting));

    m.progress("T1", AddState::SigningIn);
    m.progress("T3", AddState::Done);
    assert_eq!(
        m.state("T1"),
        Some(AddState::SigningIn),
        "an unticked row ignores progress"
    );
    assert_eq!(m.state("T3"), Some(AddState::Waiting));

    m.progress("T1", AddState::Done);
    m.progress("T4", AddState::NeedsUser);
    assert_eq!(m.state("T4"), Some(AddState::NeedsUser));
    m.progress("T4", AddState::Done);
    m.finish_add(&["T1".into(), "T4".into()]);
    assert_eq!(m.phase(), Phase::Choosing);
    assert_eq!(m.state("T1"), Some(AddState::Done));
    assert_eq!(m.state("T4"), Some(AddState::Done));
}

#[test]
fn rows_left_unfinished_are_failed_when_the_run_ends_early() {
    let mut m = model();
    m.begin_add();
    m.progress("T1", AddState::Done);
    m.finish_add(&["T1".into()]);
    assert_eq!(m.state("T1"), Some(AddState::Done));
    assert_eq!(m.state("T4"), Some(AddState::Failed));
}

#[test]
fn nothing_ticked_means_no_add() {
    let mut m = model();
    m.set_selected("T1", false);
    m.set_selected("T4", false);
    assert!(m.begin_add().is_empty());
    assert_eq!(m.phase(), Phase::Choosing);
}

#[test]
fn progress_is_ignored_while_choosing() {
    let mut m = model();
    m.progress("T1", AddState::Done);
    assert_eq!(m.state("T1"), Some(AddState::Waiting));
}

#[test]
fn skipping_the_waiting_row_marks_it_skipped_and_leaves_the_rest() {
    let mut m = model();
    m.begin_add();
    assert!(!m.skip_waiting(), "nobody waits yet");
    m.progress("T1", AddState::NeedsUser);
    assert_eq!(m.needs_user(), Some("T1 Workspace"));
    assert!(m.skip_waiting());
    assert_eq!(m.state("T1"), Some(AddState::Skipped));
    assert_eq!(m.needs_user(), None);
    m.progress("T4", AddState::Done);
    assert!(m.has_unfinished(), "the skipped row did not finish");
    m.finish_add(&["T4".to_string()]);
    assert_eq!(m.state("T1"), Some(AddState::Skipped));
}

#[test]
fn all_done_has_nothing_unfinished() {
    let mut m = WorkspacePickerModel::new(vec![choice("T1", false, false, false, false, false)]);
    m.begin_add();
    m.progress("T1", AddState::Done);
    assert!(!m.has_unfinished());
}

#[test]
fn an_added_workspace_that_needs_sign_in_can_be_ticked() {
    let mut m = WorkspacePickerModel::new(vec![choice("T1", true, false, false, false, true)]);
    assert!(m.selectable("T1"));
    assert!(!m.is_selected("T1"));
    m.toggle("T1");
    assert!(m.is_selected("T1"));
    assert_eq!(m.begin_add(), ["T1"]);
    m.progress("T1", AddState::SigningIn);
    m.progress("T1", AddState::NeedsUser);
    assert_eq!(m.state("T1"), Some(AddState::NeedsUser));
    assert_eq!(m.needs_user(), Some("T1 Workspace"));
}

#[test]
fn finishing_add_clears_needs_sign_in_on_an_added_row() {
    let mut m = WorkspacePickerModel::new(vec![choice("T1", true, false, false, false, true)]);
    assert!(m.selectable("T1"));
    m.toggle("T1");
    assert!(m.is_selected("T1"));
    assert_eq!(m.begin_add(), ["T1"]);
    m.progress("T1", AddState::SigningIn);
    m.progress("T1", AddState::NeedsUser);
    m.finish_add(&["T1".into()]);
    assert!(!m.workspaces()[0].needs_sign_in);
    assert!(m.workspaces()[0].updated);
    assert_eq!(m.state("T1"), Some(AddState::Done));
}

#[test]
fn updating_state_transitions_for_an_added_workspace() {
    let mut row = choice("T1", true, false, false, false, false);
    row.updating = true;
    let mut m = WorkspacePickerModel::new(vec![row]);
    assert!(m.workspaces()[0].updating);
    m.refresh_updated("T1");
    assert!(!m.workspaces()[0].updating);
    assert!(m.workspaces()[0].updated);
    assert!(!m.workspaces()[0].needs_sign_in);
    assert!(!m.workspaces()[0].update_error);

    let mut row = choice("T2", true, false, false, false, false);
    row.updating = true;
    let mut m = WorkspacePickerModel::new(vec![row]);
    m.refresh_needs_user("T2");
    assert!(!m.workspaces()[0].updating);
    assert!(m.workspaces()[0].needs_sign_in);
    assert!(!m.workspaces()[0].updated);
    assert!(m.selectable("T2"));

    let mut row = choice("T3", true, false, false, false, false);
    row.updating = true;
    let mut m = WorkspacePickerModel::new(vec![row]);
    m.refresh_failed("T3");
    assert!(!m.workspaces()[0].updating);
    assert!(m.workspaces()[0].update_error);
    assert!(!m.workspaces()[0].updated);
}

/// PAR-218: the service listed the workspace as signed out before the refresh;
/// once its session is saved again the row must not say so.
#[test]
fn an_updated_workspace_is_no_longer_signed_out() {
    let l = en();
    let mut row = choice("T1", true, true, false, false, false);
    row.updating = true;
    let mut m = WorkspacePickerModel::new(vec![row]);
    assert_eq!(m.rows(&l)[0].badges, ["signed out"]);
    m.refresh_updated("T1");
    assert!(m.rows(&l)[0].badges.is_empty());

    let mut m = WorkspacePickerModel::new(vec![choice("T2", false, true, false, false, false)]);
    m.toggle("T2");
    m.begin_add();
    m.finish_add(&["T2".to_string()]);
    assert!(m.rows(&l)[0].badges.is_empty());
}

fn en() -> i18n::Localizer {
    i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap()
}

#[test]
fn rows_carry_text_selection_and_enabled_state_while_choosing() {
    let l = en();
    let mut m = model();
    let rows = m.rows(&l);
    let ids: Vec<_> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["T1", "T2", "T3", "T4"]);
    assert!(rows[0].selected && rows[0].enabled);
    assert_eq!(rows[0].initials, "TW");
    assert_eq!(rows[0].status, None);
    assert!(!rows[1].selected && !rows[1].enabled);
    assert_eq!(rows[1].status.as_deref(), Some("Already added"));
    assert_eq!(rows[2].badges, ["signed out"]);
    assert_eq!(rows[3].badges, ["SSO", "2FA"]);
    m.toggle("T1");
    assert!(!m.rows(&l)[0].selected);
}

#[test]
fn row_status_follows_refresh_and_add_steps() {
    let l = en();
    let mut row = choice("T1", true, false, false, false, false);
    row.updating = true;
    let mut m = WorkspacePickerModel::new(vec![row]);
    assert_eq!(m.rows(&l)[0].status.as_deref(), Some("Updating..."));
    m.refresh_updated("T1");
    assert_eq!(m.rows(&l)[0].status.as_deref(), Some("Updated"));
    m.refresh_needs_user("T1");
    assert_eq!(m.rows(&l)[0].status.as_deref(), Some("Needs you"));
    assert!(m.rows(&l)[0].enabled);
    m.refresh_failed("T1");
    assert_eq!(m.rows(&l)[0].status.as_deref(), Some("Failed"));

    let mut m = model();
    m.begin_add();
    m.progress("T1", AddState::SigningIn);
    m.progress("T4", AddState::NeedsUser);
    let rows = m.rows(&l);
    assert_eq!(rows[0].status.as_deref(), Some("Signing in"));
    assert_eq!(rows[0].add_state, AddState::SigningIn);
    assert_eq!(rows[3].status.as_deref(), Some("Needs you"));
    assert!(!rows[0].enabled, "rows cannot be ticked while adding");
}

#[test]
fn can_confirm_needs_a_tick_and_the_choosing_phase() {
    let mut m = model();
    assert!(m.can_confirm());
    m.set_selected("T1", false);
    m.set_selected("T4", false);
    assert!(!m.can_confirm());
    m.set_selected("T1", true);
    m.begin_add();
    assert!(!m.can_confirm(), "an add is running");
}

#[test]
fn labels_count_the_ticked_rows() {
    let l = en();
    let mut m = model();
    assert_eq!(m.confirm_label(&l), "Add 2 workspaces");
    m.set_selected("T4", false);
    assert_eq!(m.confirm_label(&l), "Add one workspace");
    assert_eq!(sign_in::picker::cancel_label(&l), "Cancel");
    assert_eq!(sign_in::picker::skip_label(&l), "Skip");
    assert_eq!(sign_in::picker::close_label(&l), "Close");
    assert_eq!(
        sign_in::picker::nothing_added_text(&l),
        "No workspace could be added."
    );
}
