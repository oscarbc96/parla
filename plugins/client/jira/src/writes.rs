//! The writes of the issue panel: a comment and a move. Each one is asked
//! first: the form draws a confirmation step (Post or Move now, and Keep
//! editing) with the values as read-only text, and only that step's own
//! button reaches Jira, with the values the step froze (kept in
//! [`crate::Frozen`]), never with what its submit carries. A success is a
//! toast and the panel loaded again; a refusal draws the form again with
//! Jira's first message and the text the user typed.

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::ui::{self, ToastKind};
use parla_client_plugin_sdk::view::{Builder, FieldValue, Tone};

use crate::VIEWS;
use crate::api::{self, Transition};
use crate::ids::{self, Form};
use crate::panel;
use crate::strings;
use crate::target::Target;

/// A node of a view that is gone needs no patch.
fn patch(view: &str, node: &str, tree: Builder) -> Result<(), Error> {
    match ui::patch(view, node, &tree.build()) {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

/// What the user pressed: the host names the button last, after the fields.
fn pressed(values: &[(String, FieldValue)]) -> &str {
    match values.last() {
        Some((node, FieldValue::Toggle(true))) => node.as_str(),
        _ => "",
    }
}

fn value_of(values: &[(String, FieldValue)], id: &str) -> String {
    values
        .iter()
        .find_map(|(node, value)| match value {
            FieldValue::Text(text) | FieldValue::Choice(text) if node == id => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The Move button: reads the moves open to the issue, only now.
pub fn moves(view: &str, target: &Target) -> Result<(), Error> {
    moves_with(view, target, None)
}

/// [`moves`] with `picked` (a move's option value) selected in the picker.
fn moves_with(view: &str, target: &Target, picked: Option<&str>) -> Result<(), Error> {
    let tree = match api::transitions(&target.site, &target.key) {
        Ok(list) if list.is_empty() => {
            panel::move_note(target, &strings::t("no-moves"), Tone::Info)
        }
        Ok(list) => panel::move_form(target, &list, picked),
        Err(failure) => panel::move_note(target, &panel::failure_text(&failure), Tone::Danger),
    };
    patch(view, ids::MOVE_SLOT, tree)
}

/// A submit of one of the panel's forms.
pub fn submit(view: &str, form: Form, values: &[(String, FieldValue)]) -> Result<(), Error> {
    let pressed = pressed(values);
    match form {
        Form::Comment(target) => {
            if pressed != ids::COMMENT_POST {
                return Ok(());
            }
            let body = value_of(values, ids::COMMENT_BODY);
            let tree = if body.trim().is_empty() {
                panel::comment_warning(&target, &body, &strings::t("comment-first"))
            } else {
                // Freeze what the confirmation shows.
                VIEWS.with(|views| {
                    views.frozen.comment = Some((view.to_owned(), target.clone(), body.clone()));
                });
                panel::comment_confirm(&target, &body)
            };
            patch(view, ids::COMMENT_SLOT, tree)
        }
        Form::CommentConfirm(target) => {
            // The step is over either way; what its submit carries is ignored.
            let frozen = VIEWS.with(|views| {
                views
                    .frozen
                    .comment
                    .take()
                    .filter(|(v, t, _)| v == view && *t == target)
                    .map(|(_, _, body)| body)
            });
            let Some(body) = frozen else {
                // The confirmation was lost (the instance was dropped): post nothing.
                return patch(
                    view,
                    ids::COMMENT_SLOT,
                    panel::comment_form(&target, "", None),
                );
            };
            if pressed != ids::COMMENT_CONFIRM {
                return patch(
                    view,
                    ids::COMMENT_SLOT,
                    panel::comment_form(&target, &body, None),
                );
            }
            if body.trim().is_empty() {
                return patch(
                    view,
                    ids::COMMENT_SLOT,
                    panel::comment_warning(&target, &body, &strings::t("comment-first")),
                );
            }
            match api::add_comment(&target.site, &target.key, &body) {
                Ok(()) => {
                    // The toast is extra: the panel shows the result too.
                    let _ = ui::toast(
                        &strings::ta("comment-posted", &[("key", target.reference())]),
                        ToastKind::Success,
                    );
                    // The field leaves the view for a moment, so the host
                    // drops the text that was just posted.
                    let _ = patch(view, ids::COMMENT_SLOT, panel::comment_cleared());
                    crate::load_panel(view, &target)
                }
                Err(failure) => patch(
                    view,
                    ids::COMMENT_SLOT,
                    panel::comment_form(&target, &body, Some(&panel::failure_text(&failure))),
                ),
            }
        }
        Form::Move(target) => {
            if pressed != ids::MOVE_GO {
                return Ok(());
            }
            match panel::parse_move(&value_of(values, ids::MOVE_CHOICE)) {
                Some(picked) => {
                    let tree = panel::move_confirm(&target, &picked);
                    VIEWS.with(|views| {
                        views.frozen.moved = Some((view.to_owned(), target.clone(), picked));
                    });
                    patch(view, ids::MOVE_SLOT, tree)
                }
                None => Ok(()),
            }
        }
        Form::MoveConfirm(target) => {
            let frozen: Option<Transition> = VIEWS.with(|views| {
                views
                    .frozen
                    .moved
                    .take()
                    .filter(|(v, t, _)| v == view && *t == target)
                    .map(|(_, _, picked)| picked)
            });
            let Some(picked) = frozen else {
                return moves(view, &target);
            };
            if pressed != ids::MOVE_CONFIRM {
                return moves_with(view, &target, Some(&panel::move_value(&picked)));
            }
            match api::transition(&target.site, &target.key, &picked.id) {
                Ok(()) => {
                    let _ = ui::toast(
                        &strings::ta(
                            "moved-to",
                            &[("key", target.reference()), ("name", picked.name.as_str())],
                        ),
                        ToastKind::Success,
                    );
                    let _ = patch(view, ids::MOVE_SLOT, panel::move_slot(&target));
                    crate::load_panel(view, &target)
                }
                Err(failure) => patch(
                    view,
                    ids::MOVE_SLOT,
                    panel::move_note(&target, &panel::failure_text(&failure), Tone::Danger),
                ),
            }
        }
    }
}
