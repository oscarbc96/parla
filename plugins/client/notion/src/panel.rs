//! The panels: the sign-in steps, the page in full with its comment
//! write, and the new row form. Every write has two forms drawn in the same
//! slot node: the first press only asks, the second (the confirmation) is the
//! one that reaches the network, see [`crate`].

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Choice, Tone, button, callout, caption, code, column, divider, form,
    heading, input, label, row, select, skeleton, text, textarea,
};
use serde_json::Value;

use crate::api::{Created, Failure};
use crate::ids::{self, Write};
use crate::page::{self, clip, s};
use crate::{cards, strings};

/// Where an integration token is made.
pub const TOKEN_URL: &str = "https://www.notion.so/profile/integrations";
/// Longest comment, in characters: what one Notion rich text element takes.
pub const MAX_COMMENT_CHARS: usize = 2_000;
/// Longest row title the form is filled with or sends, in characters.
pub const MAX_TITLE_CHARS: usize = 200;
/// Longest row body the form is filled with, in characters.
pub const MAX_BODY_CHARS: usize = 9_000;
const MAX_BLOCK_CHARS: usize = 2_000;

/// A line above a form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Something the user has to do first.
    Warning(String),
    /// A write failed.
    Error { title: String, text: String },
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
    }
}

/// What to tell the user when Notion gave nothing or refused a write: its
/// own first message when it sent one.
pub fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::NotSignedIn => strings::t("not-signed-in-title"),
        Failure::Offline => strings::t("offline"),
        Failure::TooMany(seconds) => strings::too_many(*seconds),
        Failure::TooLarge => strings::t("too-large"),
        Failure::NotFound => strings::t("not-found-text"),
        Failure::Forbidden => strings::t("forbidden"),
        Failure::Refused(reason) => reason.clone(),
        Failure::Status(_) => strings::t("not-sent-text"),
    }
}

fn choices(options: &[(String, String)]) -> Vec<Choice> {
    options
        .iter()
        .map(|(value, label)| Choice {
            value: value.clone(),
            label: if label.is_empty() {
                strings::t("no-title")
            } else {
                label.clone()
            },
        })
        .collect()
}

// The token panel. The token is a secret setting, filled in Settings, which
// draws it masked; the panel explains the steps and checks what Settings holds.

/// What the sign-in panel shows below its steps.
pub enum Login<'a> {
    /// A note: no token yet, or Notion did not take it.
    Note(&'a Notice),
    /// The token works. `name` is empty when Notion gave none.
    SignedIn { name: &'a str },
}

/// The sign-in panel.
pub fn login(state: Login<'_>) -> Builder {
    if let Login::SignedIn { name } = state {
        let line = if name.is_empty() {
            strings::t("login-signed-in")
        } else {
            strings::signed_in_as(name)
        };
        return column()
            .id(ids::LOGIN_PANEL)
            .child(heading(strings::t("login-signed-in-title")))
            .child(callout(Tone::Success, line))
            .child(caption(strings::t("login-signed-in-settings")))
            .child(
                row()
                    .child(button(ids::LOGIN_CLOSE, strings::t("close")).look(ButtonLook::Primary)),
            );
    }
    let note = match state {
        Login::Note(notice) => Some(notice),
        _ => None,
    };
    column()
        .id(ids::LOGIN_PANEL)
        .child(heading(strings::t("login-title")))
        .child(caption(strings::t("login-intro")))
        .child(text(strings::t("login-step-create")))
        .child(
            row().child(
                button(ids::LOGIN_TOKEN_PAGE, strings::t("login-open-integrations"))
                    .look(ButtonLook::Ghost),
            ),
        )
        .child(text(strings::t("login-step-settings")))
        .child(text(strings::t("login-step-share")))
        .child(text(strings::t("login-step-check")))
        .children(note.map(notice_node))
        .child(
            row()
                .child(
                    button(ids::LOGIN_CHECK, strings::t("login-check")).look(ButtonLook::Primary),
                )
                .child(button(ids::LOGIN_CLOSE, strings::t("close")).look(ButtonLook::Ghost)),
        )
        .child(caption(strings::t("login-stored")))
}

// The page panel.

pub fn page_loading() -> Builder {
    column()
        .id(ids::PAGE_PANEL)
        .child(skeleton())
        .child(skeleton())
}

/// The page when it could not be read: the reason and a Retry.
pub fn page_failed(failure: &Failure) -> Builder {
    column()
        .id(ids::PAGE_PANEL)
        .child(cards::failure(failure, ids::PAGE_REFRESH.to_string()).tree)
}

/// What the panel knows about a page it shows.
pub struct PageView<'a> {
    pub page: &'a Value,
    pub blocks: &'a [Value],
    /// Notion has more blocks than the first page the panel reads.
    pub more_blocks: bool,
    /// Whoever edited last, empty when unknown.
    pub edited_by: &'a str,
    pub now: Option<i64>,
}

/// The page in full, with the comment slot empty.
pub fn page_panel(view: &PageView<'_>) -> Builder {
    let page = view.page;
    let mut panel = column()
        .id(ids::PAGE_PANEL)
        .child(caption(strings::kind_line(page::is_row(page))))
        .child(heading(page::heading(page)));
    if let Some(line) = cards::edited_line(page, view.edited_by, view.now) {
        panel = panel.child(text(line));
    }
    panel = panel.child(
        row()
            .child(button(ids::PAGE_REFRESH, strings::t("page-refresh")))
            .child(button(
                ids::open(s(page, "url")),
                strings::t("open-in-browser"),
            )),
    );
    for (name, value) in page::properties_with(page, page::PANEL_PROPERTIES, page::panel_value) {
        panel = panel.child(text(strings::property(&name, &value)));
    }
    panel = panel.child(divider());
    let body = blocks(view.blocks);
    if body.is_empty() {
        panel = panel.child(caption(strings::t("no-content")));
    }
    panel = panel.children(body);
    if view.more_blocks {
        panel = panel.child(caption(strings::t("more-blocks")));
    }
    panel
        .child(divider())
        .child(label(strings::t("comment-title")))
        .child(slot_form(Write::Comment, &[], &Fields::default(), None))
}

fn block_text(block: &Value, kind: &str) -> String {
    let body = block.get(kind).unwrap_or(&Value::Null);
    clip(
        crate::api::plain(body.get("rich_text")).trim(),
        MAX_BLOCK_CHARS,
    )
}

/// The blocks as plain text, in order: paragraphs, headings, lists, to-dos,
/// quotes, code and dividers; any other block as a short placeholder.
pub fn blocks(blocks: &[Value]) -> Vec<Builder> {
    let mut out = Vec::new();
    let mut number = 0_u32;
    for block in blocks {
        let kind = s(block, "type");
        if kind == "numbered_list_item" {
            number += 1;
        } else {
            number = 0;
        }
        let node = match kind {
            "paragraph" | "callout" | "toggle" => {
                let line = block_text(block, kind);
                (!line.is_empty()).then(|| text(line))
            }
            "heading_1" => Some(heading(block_text(block, kind))),
            "heading_2" | "heading_3" => Some(label(block_text(block, kind))),
            "bulleted_list_item" => Some(text(format!("\u{2022} {}", block_text(block, kind)))),
            "numbered_list_item" => Some(text(format!("{number}. {}", block_text(block, kind)))),
            "to_do" => {
                let done = block
                    .pointer("/to_do/checked")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                // The app font has `□` and `✓` but no ballot boxes (`☐`, `☑`).
                let mark = if done { "\u{2713}" } else { "\u{25a1}" };
                Some(text(format!("{mark} {}", block_text(block, kind))))
            }
            "quote" => Some(text(format!("> {}", block_text(block, kind)))),
            "code" => {
                let language = block.pointer("/code/language").and_then(Value::as_str);
                Some(code(block_text(block, kind), language))
            }
            "divider" => Some(divider()),
            "" => None,
            other => Some(caption(strings::block_unsupported(other))),
        };
        out.extend(node);
    }
    out
}

// Writes. A field's value arrives as the text or the choice the user left.

/// What the user left in a slot's fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    /// The comment text, or the new row's title.
    pub text: String,
    /// The picked database.
    pub choice: String,
    /// The new row's body.
    pub body: String,
}

fn comment_field(fields: &Fields) -> Vec<Builder> {
    vec![
        textarea(ids::COMMENT_BODY, strings::t("comment-label"))
            .placeholder(strings::t("comment-placeholder"))
            .value(fields.text.clone())
            .into(),
    ]
}

fn new_fields(databases: &[(String, String)], fields: &Fields) -> Vec<Builder> {
    let picked = if fields.choice.is_empty() {
        databases
            .first()
            .map(|(id, _)| id.clone())
            .unwrap_or_default()
    } else {
        fields.choice.clone()
    };
    let mut out: Vec<Builder> = Vec::new();
    if !databases.is_empty() {
        out.push(
            select(
                ids::NEW_DATABASE,
                strings::t("new-database-label"),
                choices(databases),
            )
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
        textarea(ids::NEW_BODY, strings::t("new-body-label"))
            .value(fields.body.clone())
            .into(),
    );
    out
}

fn ask_label(write: Write) -> String {
    strings::t(match write {
        Write::Comment => "comment-ask",
        Write::NewRow => "new-ask",
    })
}

fn go_label(write: Write) -> String {
    strings::t(match write {
        Write::Comment => "comment-go",
        Write::NewRow => "new-go",
    })
}

/// The slot with its form: the first press only asks. `databases` is the new
/// row form's list.
pub fn slot_form(
    write: Write,
    databases: &[(String, String)],
    fields: &Fields,
    notice: Option<&Notice>,
) -> Builder {
    let inputs = match write {
        Write::Comment => comment_field(fields),
        Write::NewRow => new_fields(databases, fields),
    };
    let mut slot =
        column()
            .id(write.slot())
            .children(notice.map(notice_node))
            .child(form(write.form()).children(inputs).child(
                row().child(button(write.ask(), ask_label(write)).look(ButtonLook::Primary)),
            ));
    if write == Write::Comment {
        slot = slot.child(caption(strings::t("posted-as-integration")));
    }
    slot
}

/// The confirmation step: the same fields with the same values, and the
/// button that writes next to Keep editing. `title` is the page's title.
pub fn slot_confirm(
    write: Write,
    title: &str,
    databases: &[(String, String)],
    fields: &Fields,
) -> Builder {
    let (question, inputs) = match write {
        Write::Comment => (strings::confirm_comment(title), comment_field(fields)),
        Write::NewRow => {
            let name = databases
                .iter()
                .find(|(id, _)| *id == fields.choice)
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            (strings::confirm_new(&name), new_fields(databases, fields))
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

// The new row panel.

/// What the new row form starts with, from a message or the composer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewDraft {
    pub title: String,
    pub body: String,
}

impl NewDraft {
    /// The title is the first line of the text; the body the whole text when
    /// the title does not hold all of it.
    pub fn from_text(text: &str) -> Self {
        let text = text.trim();
        let title = first_line(text);
        let body = if text == title {
            String::new()
        } else {
            clip_chars(text, MAX_BODY_CHARS)
        };
        Self { title, body }
    }

    pub fn fields(&self) -> Fields {
        Fields {
            text: self.title.clone(),
            choice: String::new(),
            body: self.body.clone(),
        }
    }
}

/// The first non-empty line, at most [`MAX_TITLE_CHARS`] characters.
pub fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect()
}

fn clip_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// A message link worth keeping: `https`, one token, at most 2 000 bytes (the
/// most a Notion URL property takes).
pub fn usable_link(link: &str) -> Option<&str> {
    let link = link.trim();
    (link.starts_with("https://") && link.len() <= 2_000 && !link.contains(char::is_whitespace))
        .then_some(link)
}

/// The new row panel around its slot.
pub fn new_row(
    databases: &[(String, String)],
    fields: &Fields,
    notice: Option<&Notice>,
) -> Builder {
    let none = (databases.is_empty() && notice.is_none())
        .then(|| Notice::Warning(strings::t("new-no-databases")));
    column()
        .id(ids::NEW_ROW_PANEL)
        .child(heading(strings::t("new-heading")))
        .child(caption(strings::t("new-intro")))
        .child(slot_form(
            Write::NewRow,
            databases,
            fields,
            notice.or(none.as_ref()),
        ))
}

/// The panel after Notion created the row. `inserted` says the link went
/// into the composer.
pub fn new_created(created: &Created, inserted: bool) -> Builder {
    let mut panel = column()
        .id(ids::NEW_ROW_PANEL)
        .child(heading(strings::t("new-created")))
        .child(callout(
            Tone::Success,
            strings::created_text(&created.title),
        ));
    if inserted {
        panel = panel.child(caption(strings::t("new-inserted")));
    }
    let mut actions = row();
    if crate::target::parse(&created.url).is_some() {
        panel = panel.child(caption(created.url.clone()));
        actions = actions.child(
            button(ids::open(&created.url), strings::t("open-in-browser"))
                .look(ButtonLook::Primary),
        );
    }
    panel.child(actions.child(button(ids::NEW_CLOSE, strings::t("close")).look(ButtonLook::Ghost)))
}
