//! "Create Jira issue": the New Jira issue panel. The app hands over a
//! message ([`ids::MESSAGE_FORM`]) or the user types `/jira <summary>`; the
//! panel shows a form filled in from either, and only its **Create issue**
//! button draws a confirmation step, which is the only thing that posts.
//!
//! The project list (at most [`api::MAX_LIST`]) and the issue types of the
//! picked project are read lazily and kept in memory for the open panel
//! only; a typed project key always works when the list is short.

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::ui::{self, ToastKind};
use parla_client_plugin_sdk::types::ViewId;
use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Choice, FieldValue, Tone, button, callout, caption, column,
    form as form_node, heading, input, label, row, select, text, textarea,
};

use crate::api::{self, IssueType, Project};
use crate::target::{self, Target};
use crate::{VIEWS, ids, panel, strings};

/// Jira's longest summary, in characters.
pub const MAX_SUMMARY_CHARS: usize = 255;
/// Longest description the form is filled with (Jira takes 32,767).
pub const MAX_DESCRIPTION_BYTES: usize = 30_000;

/// What the form shows: filled in from a message or a slash command, then
/// what the user typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    /// The project picked from the list.
    pub picked: String,
    /// A project key typed (or found in a link); wins over the picked one.
    pub typed: String,
    /// The id of the picked issue type.
    pub issue_type: String,
    pub summary: String,
    pub description: String,
}

/// A note above the form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Warning(String),
    Error(String),
    /// Nothing is signed in: the text, and a button to the sign-in panel.
    SignIn(String),
}

/// What the open panel offers; read from Jira, never kept after it closes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lists {
    pub projects: Vec<Project>,
    pub types: Vec<IssueType>,
    /// The project the types are the types of.
    pub types_for: String,
}

impl Draft {
    /// The summary is the first line of the message; the description the
    /// whole message and then the link back to it; the project, the one of
    /// the first Jira link in the message.
    pub fn from_message(text: &str, link: &str, urls: &[&str]) -> Self {
        let text = text.trim();
        let link = link.trim();
        let link = (link.starts_with("https://")
            && link.len() <= 2_048
            && !link.contains(char::is_whitespace))
        .then_some(link);
        let room = MAX_DESCRIPTION_BYTES - link.map_or(0, |link| link.len() + 2);
        let mut description = clip_bytes(text, room).trim_end().to_owned();
        if let Some(link) = link {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str(link);
        }
        let project = urls
            .iter()
            .filter_map(|url| target::parse(url))
            .find_map(|found| target::project_of_key(&found.key))
            .unwrap_or_default();
        Self {
            typed: project,
            summary: first_line(text),
            description,
            ..Self::default()
        }
    }

    /// `/jira <summary>`: only the summary is known.
    pub fn from_summary(args: &str) -> Self {
        Self {
            summary: first_line(args),
            ..Self::default()
        }
    }

    /// The project the issue goes to: a typed key wins over the picked one;
    /// `None` when neither is a valid key.
    pub fn project(&self) -> Option<String> {
        let typed = self.typed.trim();
        if !typed.is_empty() {
            return target::valid_project(typed);
        }
        target::valid_project(&self.picked)
    }

    /// A typed key that is in the list becomes the picked one.
    fn settle_project(&mut self, projects: &[Project]) {
        if let Some(key) = target::valid_project(&self.typed)
            && projects.iter().any(|project| project.key == key)
        {
            self.picked = key;
            self.typed.clear();
        }
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(MAX_SUMMARY_CHARS)
        .collect()
}

/// The longest prefix of `text` of at most `max` bytes, on a char boundary.
fn clip_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

impl Lists {
    /// The type to preselect: the draft's own when it is offered, else the
    /// first one.
    fn default_type(&self, wanted: &str) -> String {
        if self.types.iter().any(|item| item.id == wanted) {
            return wanted.to_owned();
        }
        self.types
            .first()
            .map(|item| item.id.clone())
            .unwrap_or_default()
    }

    fn offers(&self, project: &str) -> bool {
        !self.types.is_empty() && self.types_for == project
    }
}

// Views.

/// The form, with a note above it when nothing was created.
pub fn form(draft: &Draft, lists: &Lists, notice: Option<&Notice>) -> Builder {
    let mut tree = column()
        .id(ids::CREATE_PANEL)
        .child(heading(strings::t("create-heading")))
        .child(caption(strings::t("create-intro")));
    match notice {
        Some(Notice::Warning(text)) => tree = tree.child(callout(Tone::Warning, text.clone())),
        Some(Notice::Error(text)) => {
            tree = tree
                .child(callout(Tone::Danger, text.clone()).title(strings::t("create-not-created")))
        }
        Some(Notice::SignIn(text)) => {
            tree = tree
                .child(callout(Tone::Warning, text.clone()).title(strings::t("login-title")))
                .child(row().child(button(ids::sign_in(""), strings::t("sign-in"))))
        }
        None => {}
    }
    tree.child(fields(draft, lists, ids::CREATE_FORM))
}

/// The confirmation step: the values as read-only text (what is created is
/// what the plugin froze when this was drawn, not a field), Create now
/// posting and Keep editing going back to the form with the values.
pub fn confirm(draft: &Draft, lists: &Lists) -> Builder {
    let project = draft.project().unwrap_or_default();
    let type_name = lists
        .types
        .iter()
        .find(|item| item.id == draft.issue_type)
        .map(|item| item.name.clone())
        .unwrap_or_else(|| draft.issue_type.clone());
    let mut tree = column()
        .id(ids::CREATE_PANEL)
        .child(heading(strings::t("create-heading")))
        .child(
            callout(
                Tone::Warning,
                strings::ta(
                    "confirm-create",
                    &[("project", draft.project().unwrap_or_default().as_str())],
                ),
            )
            .title(strings::t("create-now-title")),
        )
        .child(label(strings::t("create-project-label")))
        .child(text(project));
    if !type_name.is_empty() {
        tree = tree
            .child(label(strings::t("create-type-label")))
            .child(text(type_name));
    }
    tree = tree
        .child(label(strings::t("create-summary-label")))
        .child(text(draft.summary.trim().to_owned()));
    if !draft.description.trim().is_empty() {
        tree = tree
            .child(label(strings::t("create-description-label")))
            .child(text(draft.description.clone()));
    }
    tree.child(
        form_node(ids::CREATE_CONFIRM_FORM).child(
            row()
                .child(
                    button(ids::CREATE_CONFIRM, strings::t("create-now")).look(ButtonLook::Primary),
                )
                .child(
                    button(ids::CREATE_BACK, strings::t("keep-editing")).look(ButtonLook::Ghost),
                ),
        ),
    )
}

fn fields(draft: &Draft, lists: &Lists, form_id: &str) -> Builder {
    let mut fields = form_node(form_id);
    let typed_label = if lists.projects.is_empty() {
        strings::t("create-project-label")
    } else {
        let options = lists
            .projects
            .iter()
            .map(|project| Choice {
                value: project.key.clone(),
                label: format!("{} {}", project.key, project.name)
                    .trim()
                    .to_owned(),
            })
            .collect();
        fields = fields.child(
            select(
                ids::CREATE_PROJECT,
                strings::t("create-project-label"),
                options,
            )
            .value(draft.picked.clone()),
        );
        strings::t("create-project-other")
    };
    fields = fields.child(
        input(ids::CREATE_PROJECT_TYPED, typed_label)
            .placeholder(strings::t("create-project-placeholder"))
            .value(draft.typed.clone()),
    );
    let project = draft.project().unwrap_or_default();
    if lists.offers(&project) {
        let options = lists
            .types
            .iter()
            .map(|item| Choice {
                value: item.id.clone(),
                label: item.name.clone(),
            })
            .collect();
        fields = fields.child(
            select(ids::CREATE_TYPE, strings::t("create-type-label"), options)
                .value(lists.default_type(&draft.issue_type)),
        );
    } else {
        fields = fields.child(caption(strings::t("create-type-later")));
    }
    fields = fields
        .child(
            input(ids::CREATE_SUMMARY, strings::t("create-summary-label"))
                .value(draft.summary.clone()),
        )
        .child(
            textarea(
                ids::CREATE_DESCRIPTION,
                strings::t("create-description-label"),
            )
            .value(draft.description.clone()),
        );
    fields.child(
        row()
            .child(
                button(ids::CREATE_SUBMIT, strings::t("create-submit")).look(ButtonLook::Primary),
            )
            .child(button(ids::CREATE_TYPES, strings::t("create-load-types")))
            .child(button(ids::CREATE_CANCEL, strings::t("create-cancel")).look(ButtonLook::Ghost)),
    )
}

/// The panel after Jira created the issue: its key and a button to it.
pub fn created(site: &str, key: &str) -> Builder {
    let mut actions = row();
    let mut tree = column()
        .id(ids::CREATE_PANEL)
        .child(heading(strings::t("create-created")))
        .child(callout(
            Tone::Success,
            strings::ta("create-created-text", &[("key", key)]),
        ));
    if let Some(issue) = target::valid_key(key).map(|key| Target {
        site: site.to_owned(),
        key,
    }) {
        tree = tree.child(caption(issue.url()));
        actions = actions
            .child(button(ids::open(&issue), strings::t("open-in-jira")).look(ButtonLook::Primary));
    }
    tree.child(
        actions
            .child(button(ids::CREATE_CLOSE, strings::t("create-close")).look(ButtonLook::Ghost)),
    )
}

// Behaviour.

fn lists_now() -> Lists {
    VIEWS.with(|views| {
        views
            .create
            .as_ref()
            .map(|(_, lists)| lists.clone())
            .unwrap_or_default()
    })
}

fn remember(view: &str, lists: &Lists) {
    VIEWS.with(|views| views.create = Some((view.to_owned(), lists.clone())));
}

/// Reads the types of the draft's project into `lists`; the draft's type
/// becomes one that is offered.
fn load_types(site: &str, draft: &mut Draft, lists: &mut Lists) -> Result<(), api::Failure> {
    let Some(project) = draft.project() else {
        return Ok(());
    };
    lists.types = api::issue_types(site, &project)?;
    lists.types_for = project;
    draft.issue_type = lists.default_type(&draft.issue_type);
    Ok(())
}

/// Opens the panel, or shows the form in the one already open, filled in
/// from `draft`. The project list (and the types of a known project) are
/// read first, so the form is drawn once.
pub fn open(mut draft: Draft) -> Result<ViewId, Error> {
    let mut lists = Lists::default();
    let mut notice = None;
    match api::creds() {
        Err(api::Failure::NotSignedIn | api::Failure::BadSite) => {
            notice = Some(Notice::SignIn(strings::t("create-sign-in")));
        }
        Err(failure) => notice = Some(Notice::Error(panel::failure_text(&failure))),
        Ok(creds) => {
            match api::projects(&creds.site) {
                Ok(projects) => lists.projects = projects,
                Err(failure) => notice = Some(Notice::Error(panel::failure_text(&failure))),
            }
            draft.settle_project(&lists.projects);
            // A failure here only leaves the type to Load issue types.
            let _ = load_types(&creds.site, &mut draft, &mut lists);
        }
    }
    let tree = form(&draft, &lists, notice.as_ref()).build();
    let open = VIEWS.with(|views| views.create.as_ref().map(|(view, _)| view.clone()));
    let view = match open {
        Some(view) if ui::update(&view, &tree).is_ok() => view,
        _ => ui::open_panel(ids::CREATE_PANEL_ID, &tree)?,
    };
    remember(&view, &lists);
    Ok(view)
}

fn text_of(values: &[(String, FieldValue)], id: &str) -> String {
    values
        .iter()
        .find_map(|(node, value)| match value {
            FieldValue::Text(text) | FieldValue::Choice(text) if node == id => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// What the form holds in a submit.
pub fn draft_of(values: &[(String, FieldValue)]) -> Draft {
    Draft {
        picked: text_of(values, ids::CREATE_PROJECT),
        typed: text_of(values, ids::CREATE_PROJECT_TYPED),
        issue_type: text_of(values, ids::CREATE_TYPE),
        summary: text_of(values, ids::CREATE_SUMMARY),
        description: text_of(values, ids::CREATE_DESCRIPTION),
    }
}

/// A message the app handed over, as a draft.
pub fn draft_of_message(values: &[(String, FieldValue)]) -> Draft {
    let urls: Vec<String> = values
        .iter()
        .filter_map(|(node, value)| match value {
            FieldValue::Text(url) if node == ids::MESSAGE_URL => Some(url.clone()),
            _ => None,
        })
        .collect();
    let urls: Vec<&str> = urls.iter().map(String::as_str).collect();
    Draft::from_message(
        &text_of(values, ids::MESSAGE_TEXT),
        &text_of(values, ids::MESSAGE_LINK),
        &urls,
    )
}

/// A press in the form. Cancel closes the panel; Create issue checks the
/// form and draws the confirmation step; Load issue types reads the types
/// of the project; the confirmation's Create now posts. A missing field, a
/// Keep editing or a refusal draws the form again with a note and with what
/// the user typed.
pub fn submit(view: &str, values: &[(String, FieldValue)], confirmed: bool) -> Result<(), Error> {
    // The confirmation step posts what it froze, never what its submit
    // carries; the step is over either way.
    let frozen = if confirmed {
        VIEWS.with(|views| {
            views
                .frozen
                .create
                .take()
                .filter(|(frozen_view, _)| frozen_view == view)
                .map(|(_, draft)| draft)
        })
    } else {
        None
    };
    if confirmed && frozen.is_none() {
        // The confirmation was lost (the instance was dropped): create nothing.
        let lists = lists_now();
        remember(view, &lists);
        return crate::update(view, &form(&Draft::default(), &lists, None).build());
    }
    let mut draft = frozen.unwrap_or_else(|| draft_of(values));
    // The host names the pressed button last, after the fields.
    let pressed = match values.last() {
        Some((node, FieldValue::Toggle(true))) => node.as_str(),
        _ => "",
    };
    let mut lists = lists_now();
    let show = |draft: &Draft, lists: &Lists, notice: Option<Notice>| {
        remember(view, lists);
        crate::update(view, &form(draft, lists, notice.as_ref()).build())
    };
    if pressed == ids::CREATE_CANCEL {
        VIEWS.with(|views| views.create = None);
        return crate::close(view);
    }
    if confirmed && pressed != ids::CREATE_CONFIRM {
        return show(&draft, &lists, None);
    }
    if !confirmed && pressed != ids::CREATE_SUBMIT && pressed != ids::CREATE_TYPES {
        return Ok(());
    }
    let creds = match api::creds() {
        Ok(creds) => creds,
        Err(failure) => {
            let notice = match failure {
                api::Failure::NotSignedIn | api::Failure::BadSite => {
                    Notice::SignIn(strings::t("create-sign-in"))
                }
                other => Notice::Error(panel::failure_text(&other)),
            };
            return show(&draft, &lists, Some(notice));
        }
    };
    let warn = |key: &str| Some(Notice::Warning(strings::t(key)));
    let Some(project) = draft.project() else {
        return show(&draft, &lists, warn("create-project-first"));
    };
    if pressed == ids::CREATE_TYPES {
        let notice = load_types(&creds.site, &mut draft, &mut lists)
            .err()
            .map(|failure| Notice::Error(panel::failure_text(&failure)));
        return show(&draft, &lists, notice);
    }
    let summary = draft
        .summary
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .trim();
    if summary.is_empty() {
        return show(&draft, &lists, warn("create-summary-first"));
    }
    if !confirmed {
        if !lists.offers(&project) {
            // The types of this project are not known yet: read them, and
            // let the user pick before anything is confirmed.
            let wanted = draft.issue_type.clone();
            match load_types(&creds.site, &mut draft, &mut lists) {
                Ok(()) if !wanted.is_empty() && draft.issue_type == wanted => {}
                Ok(()) => return show(&draft, &lists, warn("create-pick-type")),
                Err(failure) => {
                    let notice = Some(Notice::Error(panel::failure_text(&failure)));
                    return show(&draft, &lists, notice);
                }
            }
        }
        draft.issue_type = lists.default_type(&draft.issue_type);
        remember(view, &lists);
        let tree = confirm(&draft, &lists).build();
        VIEWS.with(|views| views.frozen.create = Some((view.to_owned(), draft)));
        return crate::update(view, &tree);
    }
    if draft.issue_type.is_empty() {
        draft.issue_type = lists.default_type("");
    }
    match api::create_issue(
        &creds.site,
        &project,
        &draft.issue_type,
        summary,
        &draft.description,
    ) {
        Ok(key) => {
            // The toast is extra: the panel shows the result too.
            let _ = ui::toast(
                &strings::ta("create-created-text", &[("key", key.as_str())]),
                ToastKind::Success,
            );
            VIEWS.with(|views| views.create = None);
            crate::update(view, &created(&creds.site, &key).build())
        }
        Err(failure) => {
            let notice = Notice::Error(panel::failure_text(&failure));
            show(&draft, &lists, Some(notice))
        }
    }
}
