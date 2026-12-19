//! The panels: the API key form, the issue in full with its three writes
//! (comment, status, assignee) and the new issue form. Every write has two
//! forms drawn in the same slot node: the first press only asks, the second
//! (the confirmation) is the one that reaches the network, see [`crate`].

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Choice, Span, Tone, badge, button, callout, caption, chip, column,
    divider, form, heading, input, label, rich, row, select, skeleton, span, text, textarea,
};
use serde_json::Value;

use crate::api::{Created, Failure};
use crate::cards::{or, s, state_tone};
use crate::ids::{self, Write};
use crate::strings;

/// Where a personal API key is made.
pub const KEY_URL: &str = "https://linear.app/settings/account/security";
const MAX_DESCRIPTION_CHARS: usize = 8_000;
const MAX_COMMENT_CHARS: usize = 1_500;
const MAX_PARAGRAPHS: usize = 40;
const MAX_COMMENT_PARAGRAPHS: usize = 8;
/// Most comments shown; also what the query asks for.
pub const MAX_COMMENTS: usize = 20;
const MAX_LABELS: usize = 20;
const MAX_OPTIONS: usize = 50;
/// Longest issue title the form is filled with or sends, in characters.
pub const MAX_TITLE_CHARS: usize = 255;
/// Longest description the form is filled with.
pub const MAX_BODY_BYTES: usize = 60_000;

/// A line above a form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Something the user has to do first.
    Warning(String),
    /// A write failed.
    Error {
        title: String,
        text: String,
    },
    Success {
        title: String,
        text: String,
    },
}

impl Notice {
    pub fn error(title_key: &str, text: String) -> Self {
        Self::Error {
            title: strings::t(title_key),
            text,
        }
    }
}

fn notice_node(notice: &Notice) -> Builder {
    match notice {
        Notice::Warning(text) => callout(Tone::Warning, text.clone()).into(),
        Notice::Error { title, text } => callout(Tone::Danger, text.clone())
            .title(title.clone())
            .into(),
        Notice::Success { title, text } => callout(Tone::Success, text.clone())
            .title(title.clone())
            .into(),
    }
}

/// What to tell the user when Linear gave nothing or refused a write: its
/// own first message when it sent one.
pub fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::NotSignedIn => strings::t("not-signed-in-title"),
        Failure::Offline => strings::t("offline"),
        Failure::TooMany => strings::t("too-many"),
        Failure::TooLarge => strings::t("too-large"),
        Failure::NotFound => strings::t("not-found"),
        Failure::Refused(reason) => reason.clone(),
        Failure::Status(_) => strings::t("not-sent-text"),
    }
}

// Reading the JSON leniently.

fn list<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
}

fn person(user: &Value) -> &str {
    or(s(user, "name"), s(user, "displayName"))
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('\u{2026}');
    out
}

/// Blank-line separated paragraphs of a markdown text, as plain text.
fn paragraphs(body: &str, max_chars: usize, max: usize) -> Vec<String> {
    clip(body.trim(), max_chars)
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .take(max)
        .map(str::to_string)
        .collect()
}

/// The workflow states of the issue's team, as `(id, name)`.
pub fn states(issue: &Value) -> Vec<(String, String)> {
    list(issue, "/team/states/nodes")
        .iter()
        .filter(|node| !s(node, "id").is_empty())
        .take(MAX_OPTIONS)
        .map(|node| (s(node, "id").to_string(), s(node, "name").to_string()))
        .collect()
}

/// The team's members, as `(id, name)`.
pub fn members(issue: &Value) -> Vec<(String, String)> {
    list(issue, "/team/members/nodes")
        .iter()
        .filter(|node| !s(node, "id").is_empty())
        .take(MAX_OPTIONS)
        .map(|node| (s(node, "id").to_string(), person(node).to_string()))
        .collect()
}

fn choices(options: &[(String, String)]) -> Vec<Choice> {
    options
        .iter()
        .map(|(value, label)| Choice {
            value: value.clone(),
            label: label.clone(),
        })
        .collect()
}

fn identifier(issue: &Value) -> &str {
    s(issue, "identifier")
}

// The API key panel.

/// The form for the key, with a note above it when there is one.
pub fn login_form(notice: Option<&Notice>) -> Builder {
    let link = Span {
        link: Some(KEY_URL.to_string()),
        ..span(strings::t("login-link"))
    };
    column()
        .id(ids::LOGIN_PANEL)
        .child(heading(strings::t("login-title")))
        .child(rich([
            span(format!("{} ", strings::t("login-intro"))),
            link,
        ]))
        .children(notice.map(notice_node))
        .child(
            form(ids::LOGIN_FORM)
                .child(
                    input(ids::LOGIN_KEY, strings::t("login-key-label"))
                        .placeholder(strings::t("login-key-placeholder")),
                )
                .child(row().child(
                    button(ids::LOGIN_SAVE, strings::t("login-save")).look(ButtonLook::Primary),
                )),
        )
        .child(caption(strings::t("login-stored")))
}

/// The key is saved. `name` is empty when Linear gave none.
pub fn login_signed_in(name: &str, notice: Option<&Notice>) -> Builder {
    let line = if name.is_empty() {
        strings::t("login-signed-in")
    } else {
        strings::signed_in_as(name)
    };
    column()
        .id(ids::LOGIN_PANEL)
        .child(heading(strings::t("login-signed-in-title")))
        .child(callout(Tone::Success, line))
        .children(notice.map(notice_node))
        .child(
            row()
                .child(button(ids::LOGIN_CLOSE, strings::t("close")).look(ButtonLook::Primary))
                .child(
                    button(ids::LOGIN_SIGN_OUT, strings::t("login-sign-out"))
                        .look(ButtonLook::Ghost),
                ),
        )
}

/// The form again, after the key was removed.
pub fn login_signed_out() -> Builder {
    login_form(Some(&Notice::Success {
        title: strings::t("login-signed-out-title"),
        text: strings::t("login-signed-out-text"),
    }))
}

// The issue panel.

pub fn issue_loading(identifier: &str) -> Builder {
    column()
        .id(ids::ISSUE_PANEL)
        .child(heading(identifier))
        .child(skeleton())
        .child(skeleton())
}

/// The issue when it could not be read: the reason and a Retry.
pub fn issue_failed(identifier: &str, failure: &Failure) -> Builder {
    column()
        .id(ids::ISSUE_PANEL)
        .child(heading(identifier))
        .child(crate::cards::failure(failure, ids::ISSUE_REFRESH.to_string()).tree)
}

/// The issue in full, with the three write slots empty.
pub fn issue(issue: &Value) -> Builder {
    let state = issue.get("state").unwrap_or(&Value::Null);
    let team = issue.get("team").unwrap_or(&Value::Null);
    let assignee = issue.get("assignee").unwrap_or(&Value::Null);
    let line = format!(
        "{} · {}",
        strings::assignee(person(assignee)),
        strings::priority(crate::cards::n(issue, "priority"))
    );
    let mut panel = column()
        .id(ids::ISSUE_PANEL)
        .child(caption(strings::issue_line(
            or(s(team, "name"), s(team, "key")),
            identifier(issue),
        )))
        .child(heading(or(s(issue, "title"), &strings::t("no-title"))))
        .child(
            row()
                .child(badge(s(state, "name"), state_tone(s(state, "type"))))
                .child(text(line)),
        )
        .child(
            row()
                .child(button(ids::ISSUE_REFRESH, strings::t("issue-refresh")))
                .child(button(
                    ids::open(s(issue, "url")),
                    strings::t("open-in-browser"),
                )),
        );
    if !s(team, "name").is_empty() {
        panel = panel.child(caption(strings::team_line(s(team, "name"))));
    }
    if let Some(project) = issue.get("project").filter(|p| p.is_object()) {
        panel = panel.child(caption(strings::project_name_line(s(project, "name"))));
    }
    if let Some(cycle) = issue.get("cycle").filter(|c| c.is_object()) {
        let name = match s(cycle, "name") {
            "" => strings::cycle_title(crate::cards::n(cycle, "number")),
            name => name.to_string(),
        };
        panel = panel.child(caption(strings::cycle_name_line(&name)));
    }
    let labels: Vec<&str> = list(issue, "/labels/nodes")
        .iter()
        .map(|l| s(l, "name"))
        .filter(|name| !name.is_empty())
        .take(MAX_LABELS)
        .collect();
    if !labels.is_empty() {
        panel = panel.child(row().children(labels.into_iter().map(chip)));
    }
    panel = panel.child(divider());
    let body = paragraphs(
        s(issue, "description"),
        MAX_DESCRIPTION_CHARS,
        MAX_PARAGRAPHS,
    );
    if body.is_empty() {
        panel = panel.child(caption(strings::t("no-description")));
    }
    panel = panel.children(body.into_iter().map(text));

    panel = panel
        .child(divider())
        .child(label(strings::t("comments-title")));
    let mut comments: Vec<&Value> = list(issue, "/comments/nodes").iter().collect();
    comments.sort_by(|a, b| s(a, "createdAt").cmp(s(b, "createdAt")));
    if comments.is_empty() {
        panel = panel.child(caption(strings::t("no-comments")));
    }
    let skipped = comments.len().saturating_sub(MAX_COMMENTS);
    for comment in comments.into_iter().skip(skipped) {
        let author = comment.get("user").map(person).unwrap_or_default();
        panel = panel
            .child(caption(strings::comment_by(
                author,
                crate::cards::day(s(comment, "createdAt")),
            )))
            .children(
                paragraphs(
                    s(comment, "body"),
                    MAX_COMMENT_CHARS,
                    MAX_COMMENT_PARAGRAPHS,
                )
                .into_iter()
                .map(text),
            );
    }
    panel = panel.child(divider());
    for write in [Write::Comment, Write::State, Write::Assignee] {
        panel = panel.child(slot_form(write, issue, &[], &Fields::default(), None));
    }
    panel
}

// Writes. A field's value arrives as the text or the choice the user left.

/// What the user left in a slot's fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// The comment text, or the new issue's title.
    pub text: String,
    /// The picked state, user or team.
    pub choice: String,
    /// The new issue's description.
    pub description: String,
}

fn comment_field(fields: &Fields) -> Vec<Builder> {
    vec![
        textarea(ids::COMMENT_BODY, strings::t("comment-label"))
            .placeholder(strings::t("comment-placeholder"))
            .value(fields.text.clone())
            .into(),
    ]
}

fn state_field(issue: &Value, fields: &Fields) -> Vec<Builder> {
    let options = states(issue);
    let current = s(issue.get("state").unwrap_or(&Value::Null), "id");
    let picked = if fields.choice.is_empty() {
        current.to_string()
    } else {
        fields.choice.clone()
    };
    vec![
        select(
            ids::STATE_PICK,
            strings::t("state-label"),
            choices(&options),
        )
        .value(picked)
        .into(),
    ]
}

/// The members with "Unassigned" first.
fn assignee_options(issue: &Value) -> Vec<(String, String)> {
    let mut options = vec![(ids::UNASSIGNED.to_string(), strings::t("unassigned"))];
    options.extend(members(issue));
    options
}

fn assignee_field(issue: &Value, fields: &Fields) -> Vec<Builder> {
    let current = s(issue.get("assignee").unwrap_or(&Value::Null), "id");
    let picked = if !fields.choice.is_empty() {
        fields.choice.clone()
    } else if current.is_empty() {
        ids::UNASSIGNED.to_string()
    } else {
        current.to_string()
    };
    vec![
        select(
            ids::ASSIGNEE_PICK,
            strings::t("assignee-label"),
            choices(&assignee_options(issue)),
        )
        .value(picked)
        .into(),
    ]
}

fn new_fields(teams: &[(String, String)], fields: &Fields) -> Vec<Builder> {
    let picked = if fields.choice.is_empty() {
        teams.first().map(|(id, _)| id.clone()).unwrap_or_default()
    } else {
        fields.choice.clone()
    };
    let mut out: Vec<Builder> = Vec::new();
    if !teams.is_empty() {
        out.push(
            select(ids::NEW_TEAM, strings::t("new-team-label"), choices(teams))
                .value(picked)
                .into(),
        );
    }
    out.push(
        input(ids::NEW_TITLE, strings::t("new-title-label"))
            .value(fields.text.clone())
            .into(),
    );
    out.push(
        textarea(ids::NEW_DESCRIPTION, strings::t("new-description-label"))
            .value(fields.description.clone())
            .into(),
    );
    out
}

fn ask_label(write: Write) -> String {
    strings::t(match write {
        Write::Comment => "comment-ask",
        Write::State => "state-ask",
        Write::Assignee => "assignee-ask",
        Write::NewIssue => "new-ask",
    })
}

fn go_label(write: Write) -> String {
    strings::t(match write {
        Write::Comment => "comment-go",
        Write::State => "state-go",
        Write::Assignee => "assignee-go",
        Write::NewIssue => "new-go",
    })
}

/// The slot with its form: the first press only asks. A write that has
/// nothing to choose from (a team without workflow states) draws nothing.
/// `issue` is the issue of the panel, `teams` the new issue form's teams.
pub fn slot_form(
    write: Write,
    issue: &Value,
    teams: &[(String, String)],
    fields: &Fields,
    notice: Option<&Notice>,
) -> Builder {
    let inputs = match write {
        Write::Comment => comment_field(fields),
        Write::State if states(issue).is_empty() => return column().id(write.slot()),
        Write::State => state_field(issue, fields),
        Write::Assignee => assignee_field(issue, fields),
        Write::NewIssue => new_fields(teams, fields),
    };
    let mut slot =
        column()
            .id(write.slot())
            .children(notice.map(notice_node))
            .child(form(write.form()).children(inputs).child(
                row().child(button(write.ask(), ask_label(write)).look(ButtonLook::Primary)),
            ));
    if write == Write::Comment {
        slot = slot.child(caption(strings::t("posted-as-you")));
    }
    slot
}

/// The confirmation step: the same fields with the same values, and the
/// button that writes next to Keep editing.
pub fn slot_confirm(
    write: Write,
    issue: &Value,
    teams: &[(String, String)],
    fields: &Fields,
) -> Builder {
    let (question, inputs) = match write {
        Write::Comment => (
            strings::confirm_comment(identifier(issue)),
            comment_field(fields),
        ),
        Write::State => {
            let name = states(issue)
                .into_iter()
                .find(|(id, _)| *id == fields.choice)
                .map(|(_, name)| name)
                .unwrap_or_default();
            (
                strings::confirm_state(identifier(issue), &name),
                state_field(issue, fields),
            )
        }
        Write::Assignee => {
            let name = if fields.choice == ids::UNASSIGNED {
                String::new()
            } else {
                members(issue)
                    .into_iter()
                    .find(|(id, _)| *id == fields.choice)
                    .map(|(_, name)| name)
                    .unwrap_or_default()
            };
            (
                strings::confirm_assignee(identifier(issue), &name),
                assignee_field(issue, fields),
            )
        }
        Write::NewIssue => {
            let team = teams
                .iter()
                .find(|(id, _)| *id == fields.choice)
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            (strings::confirm_new(&team), new_fields(teams, fields))
        }
    };
    column()
        .id(write.slot())
        .child(callout(Tone::Warning, question).title(strings::t("confirm-title")))
        .child(
            form(write.confirm_form()).children(inputs).child(
                row()
                    .child(button(write.go(), go_label(write)).look(ButtonLook::Primary))
                    .child(
                        button(write.back(), strings::t("keep-editing")).look(ButtonLook::Ghost),
                    ),
            ),
        )
}

/// A slot with nothing in it, which makes the host forget what was typed.
pub fn slot_empty(write: Write) -> Builder {
    column().id(write.slot())
}

// The new issue panel.

/// What the new issue form starts with, from a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewDraft {
    pub title: String,
    pub description: String,
}

impl NewDraft {
    /// The title is the first line of the message; the description the whole
    /// message and then the link back to it.
    pub fn from_message(text: &str, link: &str) -> Self {
        let text = text.trim();
        let title = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .chars()
            .take(MAX_TITLE_CHARS)
            .collect();
        let link = link.trim();
        let link = (link.starts_with("https://")
            && link.len() <= 2_048
            && !link.contains(char::is_whitespace))
        .then_some(link);
        // The link always fits: the text is cut to leave room for it.
        let room = MAX_BODY_BYTES - link.map_or(0, |link| link.len() + 2);
        let mut description = clip_bytes(text, room).trim_end().to_owned();
        if let Some(link) = link {
            if !description.is_empty() {
                description.push_str("\n\n");
            }
            description.push_str(link);
        }
        Self { title, description }
    }

    pub fn fields(&self) -> Fields {
        Fields {
            text: self.title.clone(),
            choice: String::new(),
            description: self.description.clone(),
        }
    }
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

/// The new issue panel around its slot.
pub fn new_issue(teams: &[(String, String)], fields: &Fields, notice: Option<&Notice>) -> Builder {
    let no_teams =
        (teams.is_empty() && notice.is_none()).then(|| Notice::Warning(strings::t("new-no-teams")));
    column()
        .id(ids::NEW_ISSUE_PANEL)
        .child(heading(strings::t("new-heading")))
        .child(caption(strings::t("new-intro")))
        .child(slot_form(
            Write::NewIssue,
            &Value::Null,
            teams,
            fields,
            notice.or(no_teams.as_ref()),
        ))
}

/// The panel after Linear created the issue.
pub fn new_created(created: &Created) -> Builder {
    let mut actions = row();
    let mut panel = column()
        .id(ids::NEW_ISSUE_PANEL)
        .child(heading(strings::t("new-created")))
        .child(callout(
            Tone::Success,
            strings::created_text(&created.identifier),
        ));
    if crate::target::parse(&created.url).is_some() {
        panel = panel.child(caption(created.url.clone()));
        actions = actions.child(
            button(ids::open(&created.url), strings::t("open-in-browser"))
                .look(ButtonLook::Primary),
        );
    }
    panel.child(actions.child(button(ids::NEW_CLOSE, strings::t("close")).look(ButtonLook::Ghost)))
}
