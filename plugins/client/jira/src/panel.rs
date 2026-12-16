//! The issue panel: the issue in full, and the writes under it: a comment
//! and a move. Each write asks first (a confirmation step with Post or
//! Move now, and Keep editing) and only then reaches Jira.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Choice, Tone, button, callout, caption, chip, column, divider, form,
    heading, label, row, select, text, textarea,
};
use serde_json::Value;

use crate::api::{Failure, Transition};

use crate::cards::{self, s};
use crate::target::Target;
use crate::{ids, strings};

/// Longest description or comment text the panel draws, in characters.
pub const MAX_TEXT_CHARS: usize = 4_000;
/// Most comments the panel draws.
pub const MAX_COMMENTS: usize = 20;
/// Bytes of text (the description and the comments together) the panel
/// draws. The host refuses a view over 262,144 bytes as a whole, and text
/// in a script of 3 or 4 bytes a character fills that quickly; the oldest
/// comments are left out first.
pub const TEXT_BUDGET_BYTES: usize = 200_000;
/// Deepest nesting of a rich text document read; deeper content is cut.
const MAX_DEPTH: usize = 12;

/// The panel while the issue loads.
pub fn loading(target: &Target) -> Builder {
    column()
        .id(ids::PANEL_ROOT)
        .child(heading(target.reference()))
        .child(caption(strings::ta(
            "panel-loading",
            &[("key", target.reference())],
        )))
}

/// The panel when its tree would be over the host's limit: a note and the
/// way to the browser.
pub fn too_large(target: &Target) -> Builder {
    column()
        .id(ids::PANEL_ROOT)
        .child(heading(target.reference()))
        .child(callout(Tone::Info, strings::t("too-large")))
        .child(row().child(
            button(ids::open(target), strings::t("open-in-browser")).look(ButtonLook::Primary),
        ))
}

/// The panel with a failure and its Retry.
pub fn failed(target: &Target, failure: &crate::api::Failure) -> Builder {
    column()
        .id(ids::PANEL_ROOT)
        .child(heading(target.reference()))
        .child(cards::failure(failure, target).tree)
}

/// The panel with the issue.
pub fn issue(issue: &Value, target: &Target) -> Builder {
    let fields = issue.get("fields").unwrap_or(&Value::Null);
    let mut tree = column()
        .id(ids::PANEL_ROOT)
        .child(cards::head(target, issue))
        .child(caption(cards::facts(fields)));
    let reporter = s(fields, "/reporter/displayName");
    if !reporter.is_empty() {
        tree = tree.child(caption(strings::ta("reported-by", &[("name", reporter)])));
    }
    let created = cards::date_of(s(fields, "/created"));
    let updated = cards::date_of(s(fields, "/updated"));
    if !created.is_empty() {
        tree = tree.child(caption(strings::ta("created-on", &[("date", created)])));
    }
    if !updated.is_empty() {
        tree = tree.child(caption(strings::ta("updated-on", &[("date", updated)])));
    }
    let labels: Vec<&str> = fields
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| labels.iter().filter_map(Value::as_str).take(20).collect())
        .unwrap_or_default();
    if !labels.is_empty() {
        tree = tree
            .child(caption(strings::t("labels-heading")))
            .child(row().children(labels.into_iter().map(chip)));
    }
    let description = plain(fields.get("description").unwrap_or(&Value::Null));
    let description_bytes = description.len();
    tree = tree
        .child(divider())
        .child(heading(strings::t("description-heading")));
    tree = tree.child(if description.is_empty() {
        caption(strings::t("no-description"))
    } else {
        text(description)
    });
    let comments = cards::comment_count(fields);
    if comments > 0 {
        tree = tree
            .child(divider())
            .child(heading(strings::comments(comments)));
        let (shown, left_out) = comments_in_budget(fields, comments, description_bytes);
        if left_out > 0 {
            tree = tree.child(caption(strings::earlier_comments(left_out)));
        }
        for (by, body) in shown {
            tree = tree.child(caption(by)).child(text(body));
        }
    }
    tree.child(
        row()
            .child(button(ids::refresh(target), strings::t("refresh")).look(ButtonLook::Primary))
            .child(
                button(ids::open(target), strings::t("open-in-browser")).look(ButtonLook::Ghost),
            ),
    )
    .child(divider())
    .child(move_slot(target))
    .child(comment_form(target, "", None))
}

/// The newest comments that fit [`TEXT_BUDGET_BYTES`] with the description
/// already drawn (`spent` bytes), as (byline, text) oldest first, and how
/// many of the issue's `total` comments are not among them.
fn comments_in_budget(fields: &Value, total: u64, spent: usize) -> (Vec<(String, String)>, u64) {
    let mut room = TEXT_BUDGET_BYTES.saturating_sub(spent);
    let mut shown = Vec::new();
    for comment in latest_comments(fields).iter().rev() {
        let name = s(comment, "/author/displayName");
        let stamp = cards::time_of(s(comment, "/created"));
        let by = strings::ta("comment-by", &[("name", name), ("time", &stamp)]);
        let body = plain(comment.get("body").unwrap_or(&Value::Null));
        let size = by.len() + body.len();
        if size > room {
            break;
        }
        room -= size;
        shown.push((by, body));
    }
    shown.reverse();
    let left_out = total.saturating_sub(shown.len() as u64);
    (shown, left_out)
}

/// The comments the panel draws: the latest [`MAX_COMMENTS`] of those the
/// issue carries, oldest first as Jira sends them.
fn latest_comments(fields: &Value) -> &[Value] {
    let all = fields
        .pointer("/comment/comments")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    &all[all.len().saturating_sub(MAX_COMMENTS)..]
}

/// What the write forms say when Jira did not do it.
pub fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Refused(message) => message.clone(),
        Failure::NotSignedIn | Failure::BadSite => strings::t("login-missing"),
        Failure::OtherSite(site) => strings::ta("sign-in-other-site", &[("site", site)]),
        Failure::Unauthorized => strings::t("write-unauthorized"),
        Failure::Forbidden => strings::t("write-forbidden"),
        Failure::NotFound => strings::t("not-found"),
        Failure::Offline => strings::t("offline"),
        Failure::TooMany => strings::t("too-many"),
        Failure::TooLarge => strings::t("too-large"),
        Failure::Status(code) => strings::ta("jira-returned", &[("code", &code.to_string())]),
    }
}

fn notice(text: &str, title: &str) -> Builder {
    callout(Tone::Danger, text.to_owned())
        .title(title.to_owned())
        .into()
}

/// The move control at rest: a button that reads the moves when pressed.
pub fn move_slot(target: &Target) -> Builder {
    column()
        .id(ids::MOVE_SLOT)
        .child(button(ids::moves(target), strings::t("move")))
}

/// The move control after a failure or when there is nothing to pick.
pub fn move_note(target: &Target, text: &str, tone: Tone) -> Builder {
    let note = callout(tone, text.to_owned());
    column()
        .id(ids::MOVE_SLOT)
        .child(if tone == Tone::Danger {
            note.title(strings::t("not-moved"))
        } else {
            note
        })
        .child(button(ids::moves(target), strings::t("move")))
}

/// A move as its picker option: the value carries the id and the name, so
/// the confirmation step needs no memory.
pub fn move_value(transition: &Transition) -> String {
    format!("{}|{}", transition.id, transition.name)
}

/// The id and the name of a picked option, the id checked.
pub fn parse_move(value: &str) -> Option<Transition> {
    let (id, name) = value.split_once('|')?;
    crate::api::numeric_id(id)?;
    Some(Transition {
        id: id.to_owned(),
        name: name.chars().take(100).collect(),
    })
}

/// The picker of the moves open to the issue.
pub fn move_form(target: &Target, moves: &[Transition], picked: Option<&str>) -> Builder {
    let options: Vec<Choice> = moves
        .iter()
        .map(|item| Choice {
            value: move_value(item),
            label: item.name.clone(),
        })
        .collect();
    let first = picked
        .map(str::to_owned)
        .or_else(|| moves.first().map(move_value))
        .unwrap_or_default();
    column().id(ids::MOVE_SLOT).child(
        form(ids::move_form(target))
            .child(select(ids::MOVE_CHOICE, strings::t("move-label"), options).value(first))
            .child(
                row().child(button(ids::MOVE_GO, strings::t("move-go")).look(ButtonLook::Primary)),
            ),
    )
}

/// The confirmation step of a move: the move as read-only text; only Move
/// now reaches Jira, with the move the plugin froze when this was drawn.
pub fn move_confirm(target: &Target, picked: &Transition) -> Builder {
    column()
        .id(ids::MOVE_SLOT)
        .child(
            callout(
                Tone::Warning,
                strings::ta(
                    "confirm-move",
                    &[("key", target.reference()), ("name", picked.name.as_str())],
                ),
            )
            .title(strings::t("confirm-move-title")),
        )
        .child(label(strings::t("move-label")))
        .child(text(picked.name.clone()))
        .child(
            form(ids::move_confirm_form(target)).child(
                row()
                    .child(
                        button(ids::MOVE_CONFIRM, strings::t("move-now")).look(ButtonLook::Primary),
                    )
                    .child(
                        button(ids::MOVE_BACK, strings::t("keep-editing")).look(ButtonLook::Ghost),
                    ),
            ),
        )
}

/// The comment form, with the text the user left in it and a note above
/// when the last try failed.
pub fn comment_form(target: &Target, body: &str, failed: Option<&str>) -> Builder {
    column()
        .id(ids::COMMENT_SLOT)
        .children(failed.map(|text| notice(text, &strings::t("not-posted"))))
        .child(
            form(ids::comment_form(target))
                .child(
                    textarea(ids::COMMENT_BODY, strings::t("comment-label"))
                        .placeholder(strings::t("comment-placeholder"))
                        .value(body.to_owned()),
                )
                .child(row().child(
                    button(ids::COMMENT_POST, strings::t("comment")).look(ButtonLook::Primary),
                )),
        )
        .child(caption(strings::t("posted-as-you")))
}

/// The same form with a warning above it (an empty comment).
pub fn comment_warning(target: &Target, body: &str, text: &str) -> Builder {
    column()
        .id(ids::COMMENT_SLOT)
        .child(callout(Tone::Warning, text.to_owned()))
        .child(
            form(ids::comment_form(target))
                .child(
                    textarea(ids::COMMENT_BODY, strings::t("comment-label"))
                        .placeholder(strings::t("comment-placeholder"))
                        .value(body.to_owned()),
                )
                .child(row().child(
                    button(ids::COMMENT_POST, strings::t("comment")).look(ButtonLook::Primary),
                )),
        )
}

/// The confirmation step of a comment: the text as read-only text (what is
/// posted is what the plugin froze when this was drawn, not a field), Post
/// reaches Jira and Keep editing draws the form again with the text.
pub fn comment_confirm(target: &Target, body: &str) -> Builder {
    column()
        .id(ids::COMMENT_SLOT)
        .child(
            callout(
                Tone::Warning,
                strings::ta("confirm-comment", &[("key", target.reference())]),
            )
            .title(strings::t("confirm-post")),
        )
        .child(label(strings::t("comment-label")))
        .child(text(body.to_owned()))
        .child(
            form(ids::comment_confirm_form(target)).child(
                row()
                    .child(
                        button(ids::COMMENT_CONFIRM, strings::t("post-now"))
                            .look(ButtonLook::Primary),
                    )
                    .child(
                        button(ids::COMMENT_BACK, strings::t("keep-editing"))
                            .look(ButtonLook::Ghost),
                    ),
            ),
        )
        .child(caption(strings::t("posted-as-you")))
}

/// What takes the place of the comment form for a moment after a post, so
/// the host forgets the text that was just posted.
pub fn comment_cleared() -> Builder {
    column().id(ids::COMMENT_SLOT)
}

/// Plain text of a rich text value: Jira's document format (ADF), or the
/// string older sites send. Blocks are separated by a line break; the
/// result is cut to [`MAX_TEXT_CHARS`].
pub fn plain(value: &Value) -> String {
    let mut out = String::new();
    match value {
        Value::String(text) => out.push_str(text),
        Value::Object(_) => walk(value, 0, &mut out),
        _ => {}
    }
    let trimmed = out.trim();
    trimmed.chars().take(MAX_TEXT_CHARS).collect()
}

fn walk(node: &Value, depth: usize, out: &mut String) {
    if depth > MAX_DEPTH || out.len() > MAX_TEXT_CHARS * 4 {
        return;
    }
    let kind = node.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "text" => out.push_str(s(node, "/text")),
        "hardBreak" => out.push('\n'),
        "mention" => out.push_str(s(node, "/attrs/text")),
        "emoji" => {
            let text = s(node, "/attrs/text");
            out.push_str(if text.is_empty() {
                s(node, "/attrs/shortName")
            } else {
                text
            });
        }
        "inlineCard" => out.push_str(s(node, "/attrs/url")),
        _ => {
            let item = kind == "listItem";
            if item {
                out.push_str("- ");
            }
            if let Some(children) = node.get("content").and_then(Value::as_array) {
                for child in children {
                    walk(child, depth + 1, out);
                }
            }
            let block = matches!(
                kind,
                "paragraph" | "heading" | "listItem" | "codeBlock" | "blockquote"
            );
            if block && !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
}
