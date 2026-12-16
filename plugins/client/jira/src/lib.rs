//! Jira previewer: previews Jira Cloud issue links (`*.atlassian.net/browse/KEY`)
//! over Jira's REST API v3, with the user's own email and API token, set in
//! Parla's Settings ([`login`]). The plugin has an `http` grant for
//! `*.atlassian.net` and never runs a local program. Every request goes to
//! the site the user signed in to: a link for another site gets a "Sign in
//! to {site}" card and no request ([`api::Failure::OtherSite`]). It also
//! writes, only after its own confirmation step: a comment and a move
//! ([`writes`]) and a new issue ([`create`]), the last one from a message
//! action or `/jira <summary>`.
//!
//! Clicks are handled without state: a node id carries what the click
//! needs ([`ids`]) and is checked again when it comes back. The only thing
//! kept in memory is which view shows the panel, the sign-in and the create
//! form (and the lists that form offers), for the host's `refresh` event,
//! which names no node; losing it only stops a refresh. Nothing polls and
//! no timer is armed.

use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, MessageRef, ViewId};
use parla_client_plugin_sdk::view::{self, Event, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state, slash};

mod adf;
mod api;
mod cards;
mod create;
mod ids;
mod login;
mod panel;
mod strings;
mod target;
mod writes;

use cards::Card;
use ids::Action;
use target::Target;

const RENDERER: &str = "jira";
const PANEL: &str = "issue";
const LOGIN_PANEL: &str = "login";

/// Which view shows what, for the `refresh` event and for the buttons that
/// redraw a view.
#[derive(Default)]
struct Views {
    panel: Option<(ViewId, Target)>,
    /// The sign-in panel and the site a card asked about.
    login: Option<(ViewId, String)>,
    /// The create panel and what its form offers.
    create: Option<(ViewId, create::Lists)>,
    /// What a confirmation step froze: the confirmed button posts exactly
    /// this, never what the submit carries. One per kind, dropped when the
    /// step is left, and lost with the instance (then nothing is posted).
    frozen: Frozen,
}

/// The values a confirmation step showed read-only.
#[derive(Default)]
struct Frozen {
    comment: Option<(ViewId, Target, String)>,
    moved: Option<(ViewId, Target, api::Transition)>,
    create: Option<(ViewId, create::Draft)>,
}

plugin_state!(static VIEWS: Views = Views {
    panel: None,
    login: None,
    create: None,
    frozen: Frozen {
        comment: None,
        moved: None,
        create: None,
    },
});

pub struct JiraPreviewer;

impl Plugin for JiraPreviewer {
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
            None => cards::cannot_preview(),
            Some(target) if !toggle("auto_expand") => cards::collapsed(&target),
            Some(target) => load(&target),
        };
        let (tree, cache_seconds) = finish(card);
        Ok(Rendered {
            tree,
            cache_seconds,
        })
    }

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        match event {
            Event::Click(node) => click(&view, &node),
            Event::Submit(submit) => submit_form(&view, &submit.form, &submit.values),
            Event::Refresh => refresh(&view),
            Event::Closed => {
                VIEWS.with(|views| {
                    if views.panel.as_ref().is_some_and(|(v, _)| *v == view) {
                        views.panel = None;
                    }
                    if views.login.as_ref().is_some_and(|(v, _)| *v == view) {
                        views.login = None;
                    }
                    if views.create.as_ref().is_some_and(|(v, _)| *v == view) {
                        views.create = None;
                    }
                    if views.frozen.comment.as_ref().is_some_and(|f| f.0 == view) {
                        views.frozen.comment = None;
                    }
                    if views.frozen.moved.as_ref().is_some_and(|f| f.0 == view) {
                        views.frozen.moved = None;
                    }
                    if views.frozen.create.as_ref().is_some_and(|f| f.0 == view) {
                        views.frozen.create = None;
                    }
                });
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `/jira <summary>`: the create panel, filled in with the summary.
    fn run_slash(
        _view: ViewId,
        name: String,
        args: String,
        _context: Context,
    ) -> Result<slash::SlashResult, Error> {
        if name.trim_start_matches('/') != ids::SLASH.trim_start_matches('/') {
            return Err(Error::NotFound);
        }
        create::open(create::Draft::from_summary(&args))?;
        Ok(slash::SlashResult::None)
    }

    /// The menu entry itself needs nothing here: the app hands the message
    /// over as the submit of [`ids::MESSAGE_FORM`] right after, which opens
    /// the create panel.
    fn message_action(_id: String, _message: MessageRef, _context: Context) -> Result<(), Error> {
        Ok(())
    }
}

export!(JiraPreviewer with [renderer, views, slash_commands, message_actions]);

fn click(view: &str, node: &str) -> Result<(), Error> {
    match node {
        ids::LOGIN_TOKEN_PAGE => ui::open_url(strings::API_TOKEN_URL),
        ids::LOGIN_CLOSE | ids::CREATE_CLOSE => close(view),
        ids::LOGIN_CHECK => check_login(view),
        _ => match ids::parse(node) {
            Some(action) => act(view, action),
            None => Ok(()),
        },
    }
}

/// A submit: the message the app handed over, the create form or one of the
/// panel's write forms.
fn submit_form(view: &str, form: &str, values: &[(String, view::FieldValue)]) -> Result<(), Error> {
    match form {
        ids::MESSAGE_FORM => create::open(create::draft_of_message(values)).map(drop),
        ids::CREATE_FORM => create::submit(view, values, false),
        ids::CREATE_CONFIRM_FORM => create::submit(view, values, true),
        _ => match ids::parse_form(form) {
            Some(form) => writes::submit(view, form, values),
            None => Ok(()),
        },
    }
}

fn act(view: &str, action: Action) -> Result<(), Error> {
    match action {
        Action::SignIn(site) => sign_in(&site),
        Action::OpenPanel(target) => open_panel(&target),
        Action::Refresh(target) => load_panel(view, &target),
        Action::Moves(target) => writes::moves(view, &target),
        Action::Open(target) => ui::open_url(&target.url()),
        Action::Preview(target) => show(view, &target),
        Action::Retry(target) => {
            if is_panel(view) {
                load_panel(view, &target)
            } else {
                show(view, &target)
            }
        }
    }
}

fn is_panel(view: &str) -> bool {
    VIEWS.with(|views| views.panel.as_ref().is_some_and(|(v, _)| v == view))
}

/// A boolean setting; on when it is unset or unreadable.
fn toggle(key: &str) -> bool {
    !matches!(
        settings::setting(key),
        Ok(Some(SettingValue::Toggle(false)))
    )
}

/// Loads the issue from Jira and builds its card; a failure is a card too.
fn load(target: &Target) -> Card {
    match api::issue(&target.site, &target.key) {
        Ok(issue) => cards::issue(&issue, target),
        Err(failure) => cards::failure(&failure, target),
    }
}

/// The card's tree, or a small note when it breaks the view rules (a tree
/// over the size limit would not be drawn at all).
fn finish(card: Card) -> (ViewTree, u32) {
    let tree = card.tree.build();
    if view::validate(&tree).is_ok() {
        (tree, card.cache)
    } else {
        let note = cards::too_large();
        (note.tree.build(), note.cache)
    }
}

/// A view that is gone needs no update.
fn update(view: &str, tree: &ViewTree) -> Result<(), Error> {
    match ui::update(view, tree) {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

fn close(view: &str) -> Result<(), Error> {
    match ui::close(view) {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

/// Loads the link's card into `view`.
fn show(view: &str, target: &Target) -> Result<(), Error> {
    update(view, &finish(load(target)).0)
}

/// Opens the panel, or shows the issue in the one already open: at once
/// with a loading tree, then filled in.
fn open_panel(target: &Target) -> Result<(), Error> {
    let tree = panel::loading(target).build();
    let open = VIEWS.with(|views| views.panel.as_ref().map(|(view, _)| view.clone()));
    let view = match open {
        Some(view) if ui::update(&view, &tree).is_ok() => view,
        _ => ui::open_panel(PANEL, &tree)?,
    };
    load_panel(&view, target)
}

/// Draws the issue (or why it could not be loaded) in the panel `view`.
fn load_panel(view: &str, target: &Target) -> Result<(), Error> {
    VIEWS.with(|views| views.panel = Some((view.to_owned(), target.clone())));
    let tree = match api::issue(&target.site, &target.key) {
        Ok(issue) => panel::issue(&issue, target),
        Err(failure) => panel::failed(target, &failure),
    };
    // Like the cards: a tree the host would refuse (over its size limit) is
    // swapped for a small note, never sent.
    let mut tree = tree.build();
    if view::validate(&tree).is_err() {
        tree = panel::too_large(target).build();
    }
    update(view, &tree)
}

/// The host's `refresh`: it names only the view, so this works from what
/// the instance remembers and does nothing when that is gone.
fn refresh(view: &str) -> Result<(), Error> {
    let panel = VIEWS.with(|views| views.panel.clone().filter(|(v, _)| v == view));
    match panel {
        Some((_, target)) => load_panel(view, &target),
        None => Ok(()),
    }
}

// Sign-in.

/// The card's Sign in button: the panel, with the site the card is about.
fn sign_in(site: &str) -> Result<(), Error> {
    let view = VIEWS.with(|views| views.login.as_ref().map(|(view, _)| view.clone()));
    let tree = login::panel(site, api::creds().ok().as_ref(), None).build();
    show_login(view.as_deref(), site, tree)
}

/// Shows a sign-in tree in the panel already open, else opens it.
fn show_login(view: Option<&str>, site: &str, tree: ViewTree) -> Result<(), Error> {
    let view = match view {
        Some(view) if ui::update(view, &tree).is_ok() => view.to_owned(),
        _ => ui::open_panel(LOGIN_PANEL, &tree)?,
    };
    VIEWS.with(|views| views.login = Some((view, site.to_owned())));
    Ok(())
}

/// Check sign-in: asks Jira who the saved email and token belong to and
/// says so in the panel. Nothing is saved here: Settings holds the sign-in.
fn check_login(view: &str) -> Result<(), Error> {
    let hint = VIEWS.with(|views| {
        views
            .login
            .as_ref()
            .filter(|(v, _)| v == view)
            .map(|(_, site)| site.clone())
            .unwrap_or_default()
    });
    let saved = api::creds();
    let outcome = match api::verify_saved() {
        Ok((creds, account)) => login::Outcome::Account(api::Account {
            // Atlassian may hide the address; the saved one stands in.
            email: if account.email.is_empty() {
                creds.email
            } else {
                account.email
            },
            ..account
        }),
        Err(failure) => {
            let site = saved.as_ref().map(|c| c.site.as_str()).unwrap_or_default();
            login::Outcome::Failed(login::notice_for(&failure, site))
        }
    };
    update(
        view,
        &login::panel(&hint, saved.ok().as_ref(), Some(&outcome)).build(),
    )
}

#[cfg(test)]
mod tests;
