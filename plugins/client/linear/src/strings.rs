//! Every string the user can see. The text lives in the plugin catalog
//! (`i18n/*.ftl`) and is read through [`t`] and [`ta`].

/// A string of the plugin's catalog in the app's language. A key the host
/// does not know comes back as the key itself.
pub fn t(key: &str) -> String {
    ta(key, &[])
}

/// [`t`] with `{ $name }` placeholders filled.
pub fn ta(key: &str, args: &[(&str, &str)]) -> String {
    parla_client_plugin_sdk::host::t(key, args).unwrap_or_else(|_| key.to_string())
}

/// "Engineering · ENG-123".
pub fn issue_line(team: &str, identifier: &str) -> String {
    ta("issue-line", &[("team", team), ("identifier", identifier)])
}

/// "Engineering, Design · project".
pub fn project_line(teams: &str) -> String {
    ta("project-line", &[("teams", teams)])
}

/// "Engineering · cycle 12".
pub fn cycle_line(team: &str, number: u64) -> String {
    ta(
        "cycle-line",
        &[("team", team), ("number", &number.to_string())],
    )
}

pub fn cycle_title(number: u64) -> String {
    ta("cycle-title", &[("number", &number.to_string())])
}

/// "Assigned to Marta Vidal", or "Unassigned".
pub fn assignee(name: &str) -> String {
    if name.is_empty() {
        t("unassigned")
    } else {
        ta("assigned-to", &[("name", name)])
    }
}

/// "Priority: High". Linear's levels are 0 (none) to 4 (low).
pub fn priority(level: u64) -> String {
    let key = match level {
        1 => "priority-1",
        2 => "priority-2",
        3 => "priority-3",
        4 => "priority-4",
        _ => "priority-0",
    };
    ta("priority-line", &[("priority", &t(key))])
}

/// "Lead: Jon Weber", or "No lead".
pub fn lead(name: &str) -> String {
    if name.is_empty() {
        t("project-no-lead")
    } else {
        ta("project-lead", &[("name", name)])
    }
}

pub fn target_date(date: &str) -> String {
    ta("target-date", &[("date", date)])
}

pub fn cycle_dates(start: &str, end: &str) -> String {
    ta("cycle-dates", &[("start", start), ("end", end)])
}

/// "42% complete" for a 0.0 to 1.0 fraction.
pub fn progress(fraction: f64) -> String {
    let percent = (fraction.clamp(0.0, 1.0) * 100.0).round() as u64;
    ta("progress-label", &[("percent", &percent.to_string())])
}

/// A project's status, in words; a status Linear adds later shows as sent.
pub fn project_status(state: &str) -> String {
    match state {
        "backlog" => t("status-backlog"),
        "planned" => t("status-planned"),
        "started" => t("status-started"),
        "paused" => t("status-paused"),
        "completed" => t("status-completed"),
        "canceled" => t("status-canceled"),
        other => other.to_string(),
    }
}

/// "Signed in as Marta Vidal".
pub fn signed_in_as(name: &str) -> String {
    ta("login-signed-in-as", &[("name", name)])
}

pub fn team_line(name: &str) -> String {
    ta("line-team", &[("name", name)])
}

pub fn project_name_line(name: &str) -> String {
    ta("line-project", &[("name", name)])
}

pub fn cycle_name_line(name: &str) -> String {
    ta("line-cycle", &[("name", name)])
}

/// "Marta Vidal · 2026-11-28".
pub fn comment_by(name: &str, date: &str) -> String {
    ta("comment-by", &[("name", name), ("date", date)])
}

pub fn confirm_comment(identifier: &str) -> String {
    ta("confirm-comment", &[("identifier", identifier)])
}

pub fn confirm_state(identifier: &str, state: &str) -> String {
    ta(
        "confirm-state",
        &[("identifier", identifier), ("state", state)],
    )
}

/// An empty `name` asks to remove the assignee.
pub fn confirm_assignee(identifier: &str, name: &str) -> String {
    if name.is_empty() {
        ta("confirm-unassign", &[("identifier", identifier)])
    } else {
        ta(
            "confirm-assignee",
            &[("identifier", identifier), ("name", name)],
        )
    }
}

pub fn confirm_new(team: &str) -> String {
    ta("confirm-new", &[("team", team)])
}

pub fn created_text(identifier: &str) -> String {
    ta("new-created-text", &[("identifier", identifier)])
}
