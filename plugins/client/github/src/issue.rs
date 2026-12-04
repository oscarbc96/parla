//! "Create issue from message": the "New issue" panel. The app hands the
//! plugin a message the user picked the action on ([`ids::ISSUE_DRAFT`]);
//! the panel shows a form filled in from it, and only its **Create issue**
//! button draws a confirmation step, then creates the issue over the API.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Choice, Tone, button, callout, caption, column, form as form_node,
    heading, input, row, select, textarea,
};

use crate::panel::Notice;
use crate::target::{self, Repo};
use crate::{ids, strings};

/// GitHub's longest issue title, in characters.
pub const MAX_TITLE_CHARS: usize = 256;
/// Longest body the form is filled with (GitHub takes 65,536 characters).
pub const MAX_BODY_BYTES: usize = 60_000;
/// Most repositories offered from one message.
pub const MAX_REPOS: usize = 8;

/// What the form shows: filled in from a message, or what the user typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    /// The repositories of the message's GitHub links, first one picked.
    pub repos: Vec<Repo>,
    /// The picked one, when the user picked another.
    pub picked: Option<String>,
    pub typed: String,
    pub title: String,
    pub body: String,
}

impl Draft {
    /// The title is the first line of the message; the body the whole
    /// message and then the link back to it.
    pub fn from_message(text: &str, link: &str, urls: &[&str]) -> Self {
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
        let mut body = clip_bytes(text, room).trim_end().to_owned();
        if let Some(link) = link {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(link);
        }
        let mut repos: Vec<Repo> = Vec::new();
        for repo in urls.iter().filter_map(|url| target::repo_of(url)) {
            if repos.len() < MAX_REPOS && !repos.contains(&repo) {
                repos.push(repo);
            }
        }
        Self {
            repos,
            picked: None,
            typed: String::new(),
            title,
            body,
        }
    }

    /// The repository the issue goes to: a typed one wins over the picked
    /// one. `None` when neither is a valid `owner/repo`.
    pub fn repo(&self) -> Option<Repo> {
        let typed = self.typed.trim();
        if !typed.is_empty() {
            return Repo::from_slug(typed);
        }
        match &self.picked {
            Some(slug) => Repo::from_slug(slug),
            None => self.repos.first().cloned(),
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

/// The "New issue" panel: the form, with a note above it when nothing was
/// created. Every field keeps its id and the value the user left in it, so
/// the host keeps what was typed when the form is drawn again.
pub fn form(draft: &Draft, notice: Option<&Notice>) -> Builder {
    column()
        .id(ids::ISSUE_PANEL)
        .child(heading(strings::ISSUE_HEADING))
        .child(caption(strings::ISSUE_INTRO))
        .children(notice.map(|notice| match notice {
            Notice::Warning(text) => callout(Tone::Warning, text.clone()),
            Notice::Error(text) => {
                callout(Tone::Danger, text.clone()).title(strings::ISSUE_NOT_CREATED)
            }
        }))
        .child(fields(draft, ids::ISSUE_FORM, false))
}

/// The confirmation step: the same fields and the same values, with Create
/// issue posting and Keep editing going back to the form.
pub fn confirm(draft: &Draft) -> Builder {
    column()
        .id(ids::ISSUE_PANEL)
        .child(heading(strings::ISSUE_HEADING))
        .child(callout(Tone::Warning, strings::CONFIRM_ISSUE).title(strings::ISSUE_CREATE_NOW))
        .child(fields(draft, ids::ISSUE_CONFIRM_FORM, true))
}

fn fields(draft: &Draft, form_id: &str, confirming: bool) -> Builder {
    let mut fields = form_node(form_id);
    let other = if draft.repos.is_empty() {
        strings::ISSUE_REPO_LABEL
    } else {
        let options = draft
            .repos
            .iter()
            .map(|repo| Choice {
                value: repo.slug(),
                label: repo.slug(),
            })
            .collect();
        let picked = draft
            .picked
            .clone()
            .or_else(|| draft.repos.first().map(Repo::slug))
            .unwrap_or_default();
        fields =
            fields.child(select(ids::ISSUE_REPO, strings::ISSUE_REPO_LABEL, options).value(picked));
        strings::ISSUE_REPO_OTHER
    };
    fields = fields
        .child(
            input(ids::ISSUE_REPO_TYPED, other)
                .placeholder(strings::ISSUE_REPO_PLACEHOLDER)
                .value(draft.typed.clone()),
        )
        .child(input(ids::ISSUE_TITLE, strings::ISSUE_TITLE_LABEL).value(draft.title.clone()))
        .child(textarea(ids::ISSUE_BODY, strings::ISSUE_BODY_LABEL).value(draft.body.clone()));
    if confirming {
        fields.child(
            row()
                .child(
                    button(ids::ISSUE_CONFIRM, strings::ISSUE_CREATE_NOW).look(ButtonLook::Primary),
                )
                .child(button(ids::ISSUE_BACK, strings::KEEP_EDITING).look(ButtonLook::Ghost)),
        )
    } else {
        fields.child(
            row()
                .child(button(ids::ISSUE_CREATE, strings::ISSUE_CREATE).look(ButtonLook::Primary))
                .child(button(ids::ISSUE_CANCEL, strings::ISSUE_CANCEL).look(ButtonLook::Ghost)),
        )
    }
}

/// The panel after GitHub created the issue: its address and a button that
/// opens it, when the answer has one.
pub fn created(url: Option<&str>) -> Builder {
    let mut actions = row();
    let mut panel = column()
        .id(ids::ISSUE_PANEL)
        .child(heading(strings::ISSUE_CREATED))
        .child(callout(Tone::Success, strings::ISSUE_CREATED_TEXT));
    if let Some(url) = url {
        panel = panel.child(caption(url));
        actions = actions
            .child(button(ids::open(url), strings::OPEN_ON_GITHUB).look(ButtonLook::Primary));
    }
    panel.child(
        actions.child(button(ids::ISSUE_CLOSE, strings::ISSUE_CLOSE).look(ButtonLook::Ghost)),
    )
}
