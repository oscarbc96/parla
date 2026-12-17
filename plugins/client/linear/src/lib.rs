//! Linear previewer: previews linear.app issue, project and cycle links over
//! Linear's GraphQL API with the user's own personal API key, and has three
//! panels: the key form (`login`), the issue in full (`issue`, with a comment,
//! a status change and an assignee change) and the new issue form
//! (`new-issue`, opened from a message's menu). The plugin has a network
//! grant for `api.linear.app` and `linear.app` and never runs a local
//! program. Every write needs a second press in the plugin's own
//! confirmation step before it reaches the network.
//!
//! Clicks are handled without state: a node id carries what the click needs
//! ([`ids`]) and is checked again when it comes back. The only thing kept is
//! what the one panel shows (its view, the issue or the teams its forms
//! use), which the forms' clicks need; losing it only stops a write.
//! Nothing is cached and nothing refreshes on a timer.

use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::host::{self, LogLevel};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, FieldValue, SubmitEvent, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state};
use serde_json::Value;

mod api;
mod cards;
mod graphql;
mod ids;
mod panel;
mod strings;
mod target;

use cards::Card;
use ids::{Action, Write};
use panel::{Fields, Notice};
use target::Target;

const RENDERER: &str = "linear";

/// What the one panel shows, with what its forms need to write.
enum Screen {
    None,
    Login,
    Issue {
        identifier: String,
        /// The issue as Linear sent it; `None` while loading or failed.
        data: Option<Value>,
    },
    /// The new issue form and its teams, as `(id, label)`.
    New(Vec<(String, String)>),
}

struct Shown {
    view: Option<ViewId>,
    panel: &'static str,
    screen: Screen,
    /// What the confirmation step last asked about: the write and the value
    /// (state, user or team) named in its question.
    asked: Option<(Write, String)>,
}

plugin_state!(static SHOWN: Shown = Shown {
    view: None,
    panel: ids::LOGIN_PANEL,
    screen: Screen::None,
    asked: None,
});

pub struct LinearPreviewer;

impl Plugin for LinearPreviewer {
    fn render(
        _view: ViewId,
        id: String,
        url: String,
        _context: Context,
    ) -> Result<Rendered, Error> {
        if id != RENDERER {
            return Err(Error::NotFound);
        }
        let card = match target::parse(&url) {
            Some(target) => load(&target),
            None => cards::cannot_preview(),
        };
        let (tree, cache_seconds) = finish(card);
        Ok(Rendered {
            tree,
            cache_seconds,
        })
    }

    fn message_action(
        id: String,
        _message: parla_client_plugin_sdk::types::MessageRef,
        _context: Context,
    ) -> Result<(), Error> {
        // The host sends the message to the `message-action` form; this only
        // says the action exists.
        if id == ids::CREATE_ISSUE_ACTION {
            Ok(())
        } else {
            Err(Error::NotFound)
        }
    }

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        match event {
            Event::Click(node) => click(&view, &node),
            Event::Submit(submit) => submit_form(&view, &submit),
            Event::Refresh => {
                let identifier = SHOWN.with(|shown| match &shown.screen {
                    Screen::Issue { identifier, .. } if shown.view.as_ref() == Some(&view) => {
                        Some(identifier.clone())
                    }
                    _ => None,
                });
                match identifier {
                    Some(identifier) => reload_issue(&view, &identifier),
                    None => Ok(()),
                }
            }
            Event::Closed => {
                SHOWN.with(|shown| {
                    if shown.view.as_ref() == Some(&view) {
                        shown.view = None;
                        shown.screen = Screen::None;
                    }
                });
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

export!(LinearPreviewer with [renderer, views, message_actions]);

fn click(view: &str, node: &str) -> Result<(), Error> {
    match ids::parse(node) {
        Some(Action::Open(url)) => ui::open_url(&url),
        Some(Action::Load(target)) => {
            let (tree, _) = finish(load(&target));
            ui::update(view, &tree)
        }
        Some(Action::SignIn) => show_login(),
        Some(Action::Panel(Target::Issue { identifier, .. })) => open_issue(&identifier),
        Some(Action::Panel(_)) => Ok(()),
        Some(Action::RefreshIssue) => {
            let identifier = SHOWN.with(|shown| match &shown.screen {
                Screen::Issue { identifier, .. } => Some(identifier.clone()),
                _ => None,
            });
            match identifier {
                Some(identifier) => reload_issue(view, &identifier),
                None => Ok(()),
            }
        }
        Some(Action::SignOut) => {
            let tree = match api::sign_out() {
                Ok(()) => panel::login_signed_out(),
                Err(failure) => {
                    let notice = Notice::error("login-not-saved", panel::failure_text(&failure));
                    panel::login_signed_in("", Some(&notice))
                }
            };
            update_panel(view, tree)
        }
        Some(Action::Close) => {
            SHOWN.with(|shown| {
                shown.view = None;
                shown.screen = Screen::None;
            });
            ui::close(view)
        }
        None => Ok(()),
    }
}

// Showing the panel.

/// Draws `tree` in the panel `panel_id`: in the view already open for it, or
/// in a new one (a plugin has one panel at a time, so another one is closed
/// first). `None` when the host has no room for it.
fn show(panel_id: &'static str, tree: &ViewTree, screen: Screen) -> Result<Option<ViewId>, Error> {
    let held = SHOWN.with(|shown| shown.view.clone().map(|v| (v, shown.panel == panel_id)));
    if let Some((view, true)) = &held
        && ui::update(view, tree).is_ok()
    {
        SHOWN.with(|shown| shown.screen = screen);
        return Ok(Some(view.clone()));
    }
    if let Some((view, _)) = held {
        let _ = ui::close(&view);
        SHOWN.with(|shown| shown.view = None);
    }
    match ui::open_panel(panel_id, tree) {
        Ok(view) => {
            SHOWN.with(|shown| {
                shown.view = Some(view.clone());
                shown.panel = panel_id;
                shown.screen = screen;
            });
            Ok(Some(view))
        }
        Err(Error::Limit(_)) => {
            let _ = ui::toast(&strings::t("panel-busy"), ui::ToastKind::Warning);
            Ok(None)
        }
        Err(other) => Err(other),
    }
}

fn show_login() -> Result<(), Error> {
    let tree = match api::token() {
        Ok(_) => panel::login_signed_in("", None),
        Err(_) => panel::login_form(None),
    }
    .build();
    show(ids::LOGIN_PANEL, &tree, Screen::Login).map(drop)
}

fn open_issue(identifier: &str) -> Result<(), Error> {
    let loading = panel::issue_loading(identifier).build();
    let screen = Screen::Issue {
        identifier: identifier.to_string(),
        data: None,
    };
    match show(ids::ISSUE_PANEL, &loading, screen)? {
        Some(view) => reload_issue(&view, identifier),
        None => Ok(()),
    }
}

/// Reads the issue again and draws it in `view`.
fn reload_issue(view: &str, identifier: &str) -> Result<(), Error> {
    let (tree, data) = match api::load_issue(identifier) {
        Ok(data) => (panel::issue(&data), Some(data)),
        Err(failure) => (panel::issue_failed(identifier, &failure), None),
    };
    SHOWN.with(|shown| {
        if shown.view.as_deref() == Some(view) {
            shown.screen = Screen::Issue {
                identifier: identifier.to_string(),
                data,
            };
        }
    });
    update_panel(view, tree)
}

/// A view that is gone needs nothing; a tree the host refuses is logged.
fn update_panel(view: &str, tree: view::Builder) -> Result<(), Error> {
    match ui::update(view, &tree.build()) {
        Err(Error::NotFound) => Ok(()),
        Err(Error::Invalid(why)) => {
            let _ = host::log(LogLevel::Warn, &format!("update refused: {why}"));
            Ok(())
        }
        other => other,
    }
}

fn patch_node(view: &str, node: &str, tree: &ViewTree) -> Result<(), Error> {
    match ui::patch(view, node, tree) {
        Err(Error::NotFound) => Ok(()),
        Err(Error::Invalid(why)) => {
            let _ = host::log(LogLevel::Warn, &format!("patch of {node} refused: {why}"));
            Ok(())
        }
        other => other,
    }
}

// Forms.

fn text_of<'a>(values: &'a [(String, FieldValue)], id: &str) -> &'a str {
    values
        .iter()
        .find_map(|(node, value)| match value {
            FieldValue::Text(text) if node == id => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

fn choice_of<'a>(values: &'a [(String, FieldValue)], id: &str) -> &'a str {
    values
        .iter()
        .find_map(|(node, value)| match value {
            FieldValue::Choice(choice) if node == id => Some(choice.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The button the host names last in a submit's values, after the fields.
fn pressed(values: &[(String, FieldValue)]) -> &str {
    match values.last() {
        Some((node, FieldValue::Toggle(true))) => node.as_str(),
        _ => "",
    }
}

fn submit_form(view: &str, submit: &SubmitEvent) -> Result<(), Error> {
    let values = &submit.values;
    match submit.form.as_str() {
        ids::LOGIN_FORM => login_save(view, text_of(values, ids::LOGIN_KEY)),
        ids::MESSAGE_ACTION_FORM => message_action(values),
        form => match ids::write_of(form) {
            Some((write, confirmed)) => write_submit(view, write, confirmed, values),
            None => Ok(()),
        },
    }
}

/// Checks the key with Linear, then keeps it. The key is never logged or
/// shown again.
fn login_save(view: &str, key: &str) -> Result<(), Error> {
    let key = key.trim();
    if key.is_empty() {
        let notice = Notice::Warning(strings::t("login-key-first"));
        return update_panel(view, panel::login_form(Some(&notice)));
    }
    let checked = api::viewer(key).and_then(|name| api::save_token(key).map(|()| name));
    match checked {
        Ok(name) => {
            let _ = ui::toast(&strings::t("login-saved-toast"), ui::ToastKind::Success);
            update_panel(view, panel::login_signed_in(&name, None))
        }
        Err(api::Failure::NotSignedIn) => {
            let notice = Notice::error("login-not-saved", strings::t("login-rejected"));
            update_panel(view, panel::login_form(Some(&notice)))
        }
        Err(failure) => {
            let notice = Notice::error("login-not-saved", panel::failure_text(&failure));
            update_panel(view, panel::login_form(Some(&notice)))
        }
    }
}

/// The message action: opens the new issue panel with the message.
fn message_action(values: &[(String, FieldValue)]) -> Result<(), Error> {
    if text_of(values, ids::MESSAGE_ACTION_ID) != ids::CREATE_ISSUE_ACTION
        && choice_of(values, ids::MESSAGE_ACTION_ID) != ids::CREATE_ISSUE_ACTION
    {
        return Ok(());
    }
    let draft = panel::NewDraft::from_message(
        text_of(values, ids::MESSAGE_TEXT),
        text_of(values, ids::MESSAGE_LINK),
    );
    let fields = draft.fields();
    let (teams, notice) = match api::teams() {
        Ok(teams) => (teams, None),
        Err(api::Failure::NotSignedIn) => return show_login(),
        Err(failure) => (
            Vec::new(),
            Some(Notice::error(
                "new-not-created",
                panel::failure_text(&failure),
            )),
        ),
    };
    let tree = panel::new_issue(&teams, &fields, notice.as_ref()).build();
    show(ids::NEW_ISSUE_PANEL, &tree, Screen::New(teams)).map(drop)
}

/// What a write form submitted.
fn fields_of(write: Write, values: &[(String, FieldValue)]) -> Fields {
    match write {
        Write::Comment => Fields {
            text: text_of(values, ids::COMMENT_BODY).to_string(),
            ..Fields::default()
        },
        Write::State => Fields {
            choice: choice_of(values, ids::STATE_PICK).to_string(),
            ..Fields::default()
        },
        Write::Assignee => Fields {
            choice: choice_of(values, ids::ASSIGNEE_PICK).to_string(),
            ..Fields::default()
        },
        Write::NewIssue => Fields {
            text: text_of(values, ids::NEW_TITLE).to_string(),
            choice: choice_of(values, ids::NEW_TEAM).to_string(),
            description: text_of(values, ids::NEW_DESCRIPTION).to_string(),
        },
    }
}

/// What the panel on screen knows: the issue (or null) and the new issue's
/// teams, when `write` belongs to it.
fn context_of(write: Write) -> Option<(Value, Vec<(String, String)>)> {
    SHOWN.with(|shown| match (&shown.screen, write) {
        (
            Screen::Issue {
                data: Some(data), ..
            },
            Write::Comment | Write::State | Write::Assignee,
        ) => Some((data.clone(), Vec::new())),
        (Screen::New(teams), Write::NewIssue) => Some((Value::Null, teams.clone())),
        _ => None,
    })
}

/// `Err(Some(notice))` asks the user for something first; `Err(None)` is a
/// value the form could not have sent.
fn check(
    write: Write,
    fields: &Fields,
    issue: &Value,
    teams: &[(String, String)],
) -> Result<(), Option<Notice>> {
    match write {
        Write::Comment => {
            if fields.text.trim().is_empty() {
                Err(Some(Notice::Warning(strings::t("comment-first"))))
            } else if fields.text.len() > panel::MAX_BODY_BYTES {
                Err(Some(Notice::Warning(strings::t("comment-too-long"))))
            } else {
                Ok(())
            }
        }
        Write::State => panel::states(issue)
            .iter()
            .any(|(id, _)| *id == fields.choice)
            .then_some(())
            .ok_or(None),
        Write::Assignee => (fields.choice == ids::UNASSIGNED
            || panel::members(issue)
                .iter()
                .any(|(id, _)| *id == fields.choice))
        .then_some(())
        .ok_or_else(|| Some(Notice::Warning(strings::t("assignee-unknown")))),
        Write::NewIssue => {
            if !teams.iter().any(|(id, _)| *id == fields.choice) {
                Err(Some(Notice::Warning(strings::t("new-team-first"))))
            } else if fields.text.trim().is_empty() {
                Err(Some(Notice::Warning(strings::t("new-title-first"))))
            } else {
                Ok(())
            }
        }
    }
}

/// The first press asks (no request); the second one writes.
fn write_submit(
    view: &str,
    write: Write,
    confirmed: bool,
    values: &[(String, FieldValue)],
) -> Result<(), Error> {
    let Some((issue, teams)) = context_of(write) else {
        return Ok(());
    };
    let fields = fields_of(write, values);
    let button = pressed(values);
    let slot = write.slot();
    if confirmed && button == write.back() {
        SHOWN.with(|shown| shown.asked = None);
        let tree = panel::slot_form(write, &issue, &teams, &fields, None).build();
        return patch_node(view, &slot, &tree);
    }
    let wanted = if confirmed { write.go() } else { write.ask() };
    if button != wanted {
        return Ok(());
    }
    match check(write, &fields, &issue, &teams) {
        Err(None) => Ok(()),
        Err(Some(notice)) => {
            let tree = panel::slot_form(write, &issue, &teams, &fields, Some(&notice)).build();
            patch_node(view, &slot, &tree)
        }
        Ok(()) if !confirmed || !was_asked(write, &fields) => {
            SHOWN.with(|shown| shown.asked = Some((write, fields.choice.clone())));
            let tree = panel::slot_confirm(write, &issue, &teams, &fields).build();
            patch_node(view, &slot, &tree)
        }
        Ok(()) => perform(view, write, &issue, &teams, &fields),
    }
}

/// Whether the question on screen named this value. A comment's question
/// names no value; the others must not write a value the user was not asked
/// about, which a select changed after the question would be.
fn was_asked(write: Write, fields: &Fields) -> bool {
    write == Write::Comment
        || SHOWN.with(|shown| {
            shown
                .asked
                .as_ref()
                .is_some_and(|(asked, choice)| *asked == write && *choice == fields.choice)
        })
}

fn perform(
    view: &str,
    write: Write,
    issue: &Value,
    teams: &[(String, String)],
    fields: &Fields,
) -> Result<(), Error> {
    SHOWN.with(|shown| shown.asked = None);
    let id = cards::s(issue, "id");
    let outcome = match write {
        Write::Comment => api::comment_create(id, fields.text.trim()).map(|()| None),
        Write::State => api::set_state(id, &fields.choice).map(|()| None),
        Write::Assignee => {
            let user = (fields.choice != ids::UNASSIGNED).then_some(fields.choice.as_str());
            api::set_assignee(id, user).map(|()| None)
        }
        Write::NewIssue => {
            let title: String = fields
                .text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or_default()
                .chars()
                .take(panel::MAX_TITLE_CHARS)
                .collect();
            api::create_issue(&fields.choice, &title, fields.description.trim()).map(Some)
        }
    };
    match outcome {
        Err(failure) => {
            let title = if write == Write::NewIssue {
                "new-not-created"
            } else {
                "not-sent"
            };
            let notice = Notice::error(title, panel::failure_text(&failure));
            let tree = panel::slot_form(write, issue, teams, fields, Some(&notice)).build();
            patch_node(view, &write.slot(), &tree)
        }
        Ok(Some(created)) => {
            let _ = ui::toast(&strings::t("new-created"), ui::ToastKind::Success);
            SHOWN.with(|shown| shown.screen = Screen::None);
            update_panel(view, panel::new_created(&created))
        }
        Ok(None) => {
            let done = match write {
                Write::Comment => "done-comment",
                Write::State => "done-state",
                _ => "done-assignee",
            };
            let _ = ui::toast(&strings::t(done), ui::ToastKind::Success);
            patch_node(view, &write.slot(), &panel::slot_empty(write).build())?;
            reload_issue(view, cards::s(issue, "identifier"))
        }
    }
}

fn load(target: &Target) -> Card {
    let url = target.url();
    match api::load(target) {
        Ok(record) => match target {
            Target::Issue { .. } => cards::issue(&record),
            Target::Project { .. } => cards::project(&record),
            Target::Cycle { .. } => cards::cycle(&record, &url),
        },
        Err(failure) => cards::failure(&failure, ids::retry(&url)),
    }
}

/// The finished tree, or the too-large card when it does not validate.
fn finish(card: Card) -> (ViewTree, u32) {
    let tree = card.tree.build();
    if view::validate(&tree).is_ok() {
        (tree, card.cache)
    } else {
        let card = cards::failure(&api::Failure::TooLarge, String::new());
        (card.tree.build(), card.cache)
    }
}

#[cfg(test)]
mod tests;
