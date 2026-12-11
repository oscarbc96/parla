//! GitHub previewer: previews github.com links over GitHub's REST API, with
//! the user's own device-flow sign-in ([`login`]). The plugin has an
//! `http` grant for `api.github.com` and `github.com`, and never runs a local
//! program. Reads are plain GETs. The four writes (a comment, an approval,
//! a request for changes and a new issue) need a second press in the
//! plugin's own confirmation step before they reach the network.
//!
//! Clicks are handled without state: a node id carries what the click
//! needs ([`ids`]) and is checked again when it comes back. The only things
//! kept in memory are which view shows which link and the device flow the
//! sign-in panel is polling, both for the host's `refresh` event, which
//! names no node; losing them only stops a refresh or a poll.

use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, FieldValue, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state};

mod api;
mod cards;
mod ids;
mod issue;
mod login;
mod markdown;
mod panel;
mod strings;
mod target;
mod time;

use api::Review;
use cards::Card;
use ids::{Action, Post};
use login::Poll;
use panel::Notice;
use target::{Repo, Target};

const RENDERER: &str = "github";
const PANEL: &str = "pr";
const LOGIN_PANEL: &str = "login";
/// Seconds between refreshes of a running workflow's card.
const REFRESH_SECONDS: u32 = 15;
const DEFAULT_MAX_LINES: usize = 40;
/// Most link views remembered for `refresh`.
const MAX_REMEMBERED: usize = 64;

/// Which view shows what, for the `refresh` event only.
#[derive(Default)]
struct Views {
    links: Vec<(ViewId, String)>,
    panel: Option<(ViewId, Repo, String)>,
    /// The "New issue" panel, reused for the next message, and the
    /// repositories its picker offers (at most [`issue::MAX_REPOS`]).
    issue: Option<ViewId>,
    issue_repos: Vec<Repo>,
    /// The sign-in panel the device-flow poll belongs to.
    login: Option<login::Session>,
    /// The sign-in panel when it shows a setup or signed-in state: no poll,
    /// but buttons still need its view.
    login_view: Option<ViewId>,
}

plugin_state!(static VIEWS: Views = Views {
    links: Vec::new(),
    panel: None,
    issue: None,
    issue_repos: Vec::new(),
    login: None,
    login_view: None,
});

pub struct GithubPreviewer;

impl Plugin for GithubPreviewer {
    fn render(view: ViewId, id: String, url: String, _context: Context) -> Result<Rendered, Error> {
        if id != RENDERER {
            return Err(Error::NotFound);
        }
        let card = match target::parse(&url) {
            None => cards::cannot_preview(),
            Some(target) if !toggle("auto_expand") => cards::collapsed(&target),
            Some(target) => {
                let card = load(&target, max_lines());
                keep_fresh(&view, &target, &card);
                card
            }
        };
        let (tree, cache_seconds) = finish(card);
        Ok(Rendered {
            tree,
            cache_seconds,
        })
    }

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        match event {
            Event::Click(node) if node == ids::ISSUE_CLOSE => close(&view),
            Event::Click(node) => match ids::parse(&node) {
                // Only a submit of the reply form posts.
                Some(Action::Compose(..)) | None => Ok(()),
                Some(action) => act(&view, action),
            },
            // The app hands over the message the user picked "Create issue
            // from message" on: only the form is opened.
            Event::Submit(submit) if submit.form == ids::ISSUE_DRAFT => {
                open_issue(&issue_draft(&submit.values))
            }
            Event::Submit(submit) if submit.form == ids::ISSUE_FORM => {
                submit_issue(&view, &submit.values, false)
            }
            Event::Submit(submit) if submit.form == ids::ISSUE_CONFIRM_FORM => {
                submit_issue(&view, &submit.values, true)
            }
            Event::Submit(submit) => match ids::parse(&submit.form) {
                Some(Action::Compose(repo, number)) => {
                    let text = submit.values.iter().find_map(|(node, value)| match value {
                        FieldValue::Text(text) if node == ids::BODY => Some(text.as_str()),
                        _ => None,
                    });
                    // The host names the pressed button last, after the fields.
                    let pressed = match submit.values.last() {
                        Some((node, FieldValue::Toggle(true))) => node.as_str(),
                        _ => "",
                    };
                    match (ids::post_of(pressed), ids::parse(pressed)) {
                        (Some(what), _) => {
                            ask_to_post(&view, what, &repo, &number, text.unwrap_or_default())
                        }
                        // "Open on GitHub" sits in the same row of the form.
                        (None, Some(Action::Open(target))) => ui::open_url(&target.url()),
                        _ => Ok(()),
                    }
                }
                Some(Action::ConfirmCompose(repo, number, what)) => {
                    let text = submit.values.iter().find_map(|(node, value)| match value {
                        FieldValue::Text(text) if node == ids::BODY => Some(text.as_str()),
                        _ => None,
                    });
                    let pressed = match submit.values.last() {
                        Some((node, FieldValue::Toggle(true))) => node.as_str(),
                        _ => "",
                    };
                    if pressed == ids::POST_CONFIRM {
                        post(&view, what, &repo, &number, text.unwrap_or_default())
                    } else {
                        let tree = panel::compose(&repo, &number, None).build();
                        match ui::patch(&view, ids::COMPOSE, &tree) {
                            Err(Error::NotFound | Error::Invalid(_)) => Ok(()),
                            other => other,
                        }
                    }
                }
                _ => Ok(()),
            },
            Event::Tab(tab) => {
                // The tree the host holds has every tab: it shows the picked
                // one by itself, and GitHub is not asked again. Only Refresh and
                // a post load the pull request again. An instance made after
                // the panel was drawn learns here which view shows it.
                if let Some(Action::Tab(repo, number)) = ids::parse(&tab.node) {
                    VIEWS.with(|views| views.panel = Some((view, repo, number)));
                }
                Ok(())
            }
            Event::Refresh => refresh(&view),
            Event::Closed => {
                VIEWS.with(|views| {
                    views.links.retain(|(v, _)| *v != view);
                    if views.panel.as_ref().is_some_and(|(v, ..)| *v == view) {
                        views.panel = None;
                    }
                    if views.issue.as_ref() == Some(&view) {
                        views.issue = None;
                    }
                    if views.login.as_ref().is_some_and(|s| s.view == view) {
                        views.login = None;
                    }
                    if views.login_view.as_ref() == Some(&view) {
                        views.login_view = None;
                    }
                });
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

export!(GithubPreviewer with [renderer, views]);

fn act(view: &str, action: Action) -> Result<(), Error> {
    match action {
        Action::OpenPanel(repo, number) => open_panel(&repo, &number),
        Action::RefreshPanel(repo, number) => refresh_panel(view, &repo, &number),
        // A tab change is a `tab` event, never a click.
        Action::Tab(..) => Ok(()),
        Action::CopyCheckout(number) => ui::copy(&strings::checkout_command(&number)),
        Action::SignIn => sign_in(),
        Action::Login(button) => login_button(&button),
        Action::Open(target) => ui::open_url(&target.url()),
        Action::Load(target) => show(view, &target, max_lines()),
        Action::More(limit, target) => show(view, &target, limit),
        // Reached only through a submit, see `view_event`.
        Action::Compose(..) | Action::ConfirmCompose(..) => Ok(()),
    }
}

/// Draws the reply form again in place. A view that is gone, or one that
/// shows no form any more, needs no redraw.
fn redraw_compose(
    view: &str,
    repo: &Repo,
    number: &str,
    notice: Option<&Notice>,
) -> Result<(), Error> {
    let tree = panel::compose(repo, number, notice).build();
    match ui::patch(view, ids::COMPOSE, &tree) {
        Err(Error::NotFound | Error::Invalid(_)) => Ok(()),
        other => other,
    }
}

/// A submit of the reply form: checks it and draws the confirmation step.
/// An empty reply runs nothing; a request for changes needs a text first;
/// an approval takes one or none.
fn ask_to_post(view: &str, what: Post, repo: &Repo, number: &str, text: &str) -> Result<(), Error> {
    let text = text.trim();
    match what {
        Post::Reply if text.is_empty() => return Ok(()),
        Post::Review(Review::RequestChanges) if text.is_empty() => {
            let notice = Notice::Warning(strings::WRITE_FIRST.to_string());
            return redraw_compose(view, repo, number, Some(&notice));
        }
        _ => {}
    }
    let tree = panel::confirm(repo, number, what).build();
    match ui::patch(view, ids::COMPOSE, &tree) {
        Err(Error::NotFound | Error::Invalid(_)) => Ok(()),
        other => other,
    }
}

/// The confirmation's Post button: posts the comment or the review with the
/// text of the field.
fn post(view: &str, what: Post, repo: &Repo, number: &str, text: &str) -> Result<(), Error> {
    let text = text.trim();
    if matches!(what, Post::Reply) && text.is_empty() {
        return Ok(());
    }
    if matches!(what, Post::Review(Review::RequestChanges)) && text.is_empty() {
        let notice = Notice::Warning(strings::WRITE_FIRST.to_string());
        return redraw_compose(view, repo, number, Some(&notice));
    }
    progress(view, Some(strings::POSTING));
    let (result, done) = match what {
        Post::Reply => (api::pr_comment(repo, number, text), strings::REPLY_POSTED),
        Post::Review(review) => (
            api::pr_review(repo, number, review, Some(text)),
            match review {
                Review::Approve => strings::PR_APPROVED,
                Review::RequestChanges => strings::CHANGES_REQUESTED,
            },
        ),
    };
    match result {
        Ok(()) => {
            // The toast is extra: the panel below shows the result too.
            let _ = ui::toast(done, ui::ToastKind::Success);
            // The field leaves the view for a moment, so the host drops
            // the text that was just posted.
            let _ = ui::patch(view, ids::COMPOSE, &panel::compose_cleared().build());
            refresh_panel(view, repo, number)
        }
        // The form is drawn again with the reason above it; the host keeps
        // the typed text, because the field is the same.
        Err(failure) => {
            progress(view, None);
            redraw_compose(view, repo, number, Some(&panel::write_failure(&failure)))
        }
    }
}

/// The message the app handed over, as a filled-in form.
fn issue_draft(values: &[(String, FieldValue)]) -> issue::Draft {
    let text_of = |id: &str| {
        values.iter().find_map(|(node, value)| match value {
            FieldValue::Text(text) if node == id => Some(text.as_str()),
            _ => None,
        })
    };
    let urls: Vec<&str> = values
        .iter()
        .filter_map(|(node, value)| match value {
            FieldValue::Text(url) if node == ids::ISSUE_URL => Some(url.as_str()),
            _ => None,
        })
        .collect();
    issue::Draft::from_message(
        text_of(ids::ISSUE_TEXT).unwrap_or_default(),
        text_of(ids::ISSUE_LINK).unwrap_or_default(),
        &urls,
    )
}

/// Opens the "New issue" panel, or shows the form in the one already
/// open (a plugin may have one panel at a time in a window).
fn open_issue(draft: &issue::Draft) -> Result<(), Error> {
    let tree = issue::form(draft, None).build();
    let open = VIEWS.with(|views| {
        views
            .issue
            .clone()
            .or_else(|| views.panel.as_ref().map(|(view, ..)| view.clone()))
    });
    let view = match open {
        Some(view) if ui::update(&view, &tree).is_ok() => view,
        _ => ui::open_panel(ids::ISSUE_PANEL, &tree)?,
    };
    VIEWS.with(|views| {
        if views.panel.as_ref().is_some_and(|(v, ..)| *v == view) {
            views.panel = None;
        }
        views.issue = Some(view);
        views.issue_repos = draft.repos.clone();
    });
    Ok(())
}

fn close(view: &str) -> Result<(), Error> {
    match ui::close(view) {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

/// A press in the issue form. Cancel closes the panel; Create issue checks
/// the form and draws its confirmation step; the confirmation's Create
/// issue posts it. A missing field, a no or a refusal draws the form again
/// with a note and with what the user typed.
fn submit_issue(view: &str, values: &[(String, FieldValue)], confirmed: bool) -> Result<(), Error> {
    // The picker offers what it offered when the form was opened.
    let mut draft = issue::Draft {
        repos: VIEWS.with(|views| views.issue_repos.clone()),
        ..issue::Draft::default()
    };
    for (node, value) in values {
        match (node.as_str(), value) {
            (ids::ISSUE_REPO, FieldValue::Choice(slug)) => {
                if let Some(repo) = Repo::from_slug(slug) {
                    if !draft.repos.contains(&repo) && draft.repos.len() < issue::MAX_REPOS {
                        draft.repos.push(repo);
                    }
                    draft.picked = Some(slug.clone());
                }
            }
            (ids::ISSUE_REPO_TYPED, FieldValue::Text(text)) => draft.typed = text.clone(),
            (ids::ISSUE_TITLE, FieldValue::Text(text)) => draft.title = text.clone(),
            (ids::ISSUE_BODY, FieldValue::Text(text)) => draft.body = text.clone(),
            _ => {}
        }
    }
    // The host names the pressed button last, after the fields.
    let pressed = match values.last() {
        Some((node, FieldValue::Toggle(true))) => node.as_str(),
        _ => "",
    };
    if pressed == ids::ISSUE_CANCEL {
        return close(view);
    }
    if confirmed && pressed != ids::ISSUE_CONFIRM {
        return update(view, &issue::form(&draft, None).build());
    }
    if !confirmed && pressed != ids::ISSUE_CREATE {
        return Ok(());
    }
    let warn = |text: &str| Notice::Warning(text.to_string());
    let title = draft.title.trim().lines().next().unwrap_or_default().trim();
    let checked = match draft.repo() {
        None => Err(warn(strings::ISSUE_REPO_FIRST)),
        Some(_) if title.is_empty() => Err(warn(strings::ISSUE_TITLE_FIRST)),
        Some(_) if draft.body.trim().is_empty() => Err(warn(strings::ISSUE_BODY_FIRST)),
        Some(repo) => Ok(repo),
    };
    if !confirmed {
        return match checked {
            Ok(_) => update(view, &issue::confirm(&draft).build()),
            Err(notice) => update(view, &issue::form(&draft, Some(&notice)).build()),
        };
    }
    let result = checked.and_then(|repo| {
        api::issue_create(&repo, title, &draft.body).map_err(|failure| match failure {
            api::Failure::Status(_) => Notice::Error(strings::ISSUE_NOT_CREATED_TEXT.to_string()),
            other => panel::write_failure(&other),
        })
    });
    match result {
        Ok(url) => {
            // The toast is extra: the panel shows the result too.
            let _ = ui::toast(strings::ISSUE_CREATED, ui::ToastKind::Success);
            let url = matches!(target::parse(&url), Some(target::Target::Issue { .. }))
                .then_some(url.as_str());
            update(view, &issue::created(url).build())
        }
        Err(notice) => update(view, &issue::form(&draft, Some(&notice)).build()),
    }
}

/// The card's sign-in button: opens the panel, or starts a device flow when
/// the build carries Parla's client ID.
fn sign_in() -> Result<(), Error> {
    let view = VIEWS.with(|views| views.login_view.clone());
    if api::signed_in() {
        let tree = login::signed_in().build();
        show_login(view.as_deref(), tree)?;
        return Ok(());
    }
    begin_login(view.as_deref()).map(drop)
}

/// Starts a new device flow and draws it in `view` (or a new panel).
fn begin_login(view: Option<&str>) -> Result<String, Error> {
    let Some(client) = login::client_id() else {
        let tree = login::not_configured().build();
        return show_login(view, tree);
    };
    match login::start(&client) {
        Ok(device) => {
            let tree = login::waiting(&device.user_code, &device.uri).build();
            let view = show_login(view, tree)?;
            let seconds = device.interval.max(5).min(u32::MAX as u64) as u32;
            let session = login::Session {
                view: view.clone(),
                client,
                device: device.device,
                user_code: device.user_code,
                uri: device.uri,
                interval: device.interval,
                expires_at: device.expires_at,
            };
            VIEWS.with(|views| views.login = Some(session));
            // Refused when one is already pending for this view.
            let _ = ui::refresh_after(&view, seconds);
            Ok(view)
        }
        Err(failure) => {
            let tree = login::failed(&failure).build();
            show_login(view, tree)
        }
    }
}

/// Shows a sign-in tree in the panel already open, else opens it.
fn show_login(view: Option<&str>, tree: ViewTree) -> Result<String, Error> {
    let view = match view {
        Some(view) if ui::update(view, &tree).is_ok() => view.to_owned(),
        _ => ui::open_panel(LOGIN_PANEL, &tree)?,
    };
    VIEWS.with(|views| views.login_view = Some(view.clone()));
    Ok(view)
}

fn login_button(button: &str) -> Result<(), Error> {
    match button {
        ids::LOGIN_CLOSE => {
            let view = VIEWS.with(|views| {
                views
                    .login_view
                    .clone()
                    .or_else(|| views.login.as_ref().map(|session| session.view.clone()))
            });
            match view {
                Some(view) => close(&view),
                None => Ok(()),
            }
        }
        ids::LOGIN_RETRY => {
            let view = VIEWS.with(|views| views.login_view.clone());
            VIEWS.with(|views| views.login = None);
            match view {
                Some(view) => begin_login(Some(&view)).map(drop),
                None => begin_login(None).map(drop),
            }
        }
        ids::LOGIN_SIGNOUT => {
            login::sign_out().map_err(|_| Error::Failed("sign out".into()))?;
            VIEWS.with(|views| views.login = None);
            let view = VIEWS.with(|views| views.login_view.clone());
            let tree = login::signed_out().build();
            show_login(view.as_deref(), tree).map(drop)
        }
        ids::LOGIN_OPEN => {
            let uri = VIEWS.with(|views| {
                views
                    .login
                    .as_ref()
                    .map(|session| session.uri.clone())
                    .unwrap_or_else(|| strings::LOGIN_DEVICE_URL.to_owned())
            });
            ui::open_url(&uri)
        }
        ids::LOGIN_COPY => {
            let code = VIEWS.with(|views| {
                views
                    .login
                    .as_ref()
                    .map(|session| session.user_code.clone())
            });
            match code {
                Some(code) => ui::copy(&code),
                None => Ok(()),
            }
        }
        ids::LOGIN_MANAGE => match login::app_access_url() {
            Some(url) => ui::open_url(&url),
            None => Ok(()),
        },
        _ => Ok(()),
    }
}

/// One poll of the device flow, from the host's refresh. Returns whether
/// the view was the sign-in panel's.
fn poll_login(view: &str) -> Result<bool, Error> {
    let session = VIEWS.with(|views| {
        views
            .login
            .as_ref()
            .filter(|session| session.view == view)
            .cloned()
    });
    let Some(session) = session else {
        return Ok(false);
    };
    if session
        .expires_at
        .is_some_and(|at| time::now().is_some_and(|now| now >= at))
    {
        VIEWS.with(|views| views.login = None);
        update(view, &login::expired().build())?;
        return Ok(true);
    }
    match login::poll(&session.client, &session.device) {
        Ok(Poll::Pending) => {
            let _ = ui::refresh_after(view, session.interval.max(5) as u32);
        }
        Ok(Poll::SlowDown(interval)) => {
            let next = if interval == 0 {
                session.interval.saturating_add(5)
            } else {
                interval
            };
            VIEWS.with(|views| {
                if let Some(session) = views.login.as_mut() {
                    session.interval = next;
                }
            });
            let _ = ui::refresh_after(view, next.max(5) as u32);
        }
        Ok(Poll::Token(token)) => {
            login::save_token(&token).map_err(|_| Error::Failed("save token".into()))?;
            VIEWS.with(|views| views.login = None);
            let _ = ui::toast(strings::LOGIN_SIGNED_IN_TITLE, ui::ToastKind::Success);
            update(view, &login::signed_in().build())?;
        }
        Ok(Poll::Denied) => {
            VIEWS.with(|views| views.login = None);
            update(view, &login::denied().build())?;
        }
        Ok(Poll::Expired) => {
            VIEWS.with(|views| views.login = None);
            update(view, &login::expired().build())?;
        }
        Ok(Poll::Refused(reason)) => {
            VIEWS.with(|views| views.login = None);
            let failure = api::Failure::Refused(reason);
            update(view, &login::failed(&failure).build())?;
        }
        Err(failure) => {
            VIEWS.with(|views| views.login = None);
            update(view, &login::failed(&failure).build())?;
        }
    }
    Ok(true)
}

/// A boolean setting; on when it is unset or unreadable.
fn toggle(key: &str) -> bool {
    !matches!(
        settings::setting(key),
        Ok(Some(SettingValue::Toggle(false)))
    )
}

fn max_lines() -> usize {
    match settings::setting("max_lines") {
        Ok(Some(SettingValue::Number(lines))) if lines.is_finite() => {
            (lines as usize).clamp(5, 200)
        }
        _ => DEFAULT_MAX_LINES,
    }
}

/// Loads the link from GitHub and builds its card; a failure is a card too.
/// `limit` is how many lines of code to show.
fn load(target: &Target, limit: usize) -> Card {
    let url = target.url();
    let step = max_lines();
    let result = match target {
        Target::Pull { repo, number } => {
            api::pr_view(repo, number, false).map(|pr| cards::pull(&pr, repo, number, &url))
        }
        Target::Issue { repo, number } => {
            api::issue_view(repo, number).map(|issue| cards::issue(&issue, repo, number))
        }
        Target::Commit { repo, sha } => api::api_repo(repo, &format!("commits/{sha}"))
            .map(|commit| cards::commit(&commit, repo, sha)),
        Target::Run { repo, id } => api::api_repo(repo, &format!("actions/runs/{id}")).map(|run| {
            let jobs = api::api_repo(repo, &format!("actions/runs/{id}/jobs")).ok();
            cards::run(&run, jobs.as_ref(), id)
        }),
        Target::Blob {
            repo,
            git_ref,
            path,
            ..
        } => {
            if toggle("show_code") {
                api::file_at_ref(repo, git_ref, path)
                    .map(|bytes| cards::blob(target, Some(&bytes), limit, step))
            } else {
                Ok(cards::blob(target, None, limit, step))
            }
        }
        Target::Gist { id, .. } => api::api_gist(id)
            .map(|gist| cards::gist(&gist, target, toggle("show_code"), limit, step)),
    };
    result.unwrap_or_else(|failure| cards::failure(&failure, ids::retry(&url)))
}

/// The card's tree, or a small note when it breaks the view rules (a
/// tree over the size limit would not be drawn at all).
fn finish(card: Card) -> (ViewTree, u32) {
    let tree = card.tree.build();
    if view::validate(&tree).is_ok() {
        (tree, card.cache)
    } else {
        let card = cards::failure(&api::Failure::TooLarge, String::new());
        (card.tree.build(), card.cache)
    }
}

/// Asks for a refresh while the card shows something still running, and
/// remembers the link for it.
fn keep_fresh(view: &str, target: &Target, card: &Card) {
    if !card.live {
        return;
    }
    VIEWS.with(|views| {
        views.links.retain(|(v, _)| v != view);
        if views.links.len() >= MAX_REMEMBERED {
            views.links.remove(0);
        }
        views.links.push((view.to_string(), target.url()));
    });
    // Refused when one is already pending for this view: nothing to do.
    let _ = ui::refresh_after(view, REFRESH_SECONDS);
}

/// A view that is gone needs no update.
fn update(view: &str, tree: &ViewTree) -> Result<(), Error> {
    match ui::update(view, tree) {
        Err(Error::NotFound) => Ok(()),
        other => other,
    }
}

/// Loads the link's card into `view`.
fn show(view: &str, target: &Target, limit: usize) -> Result<(), Error> {
    let card = load(target, limit);
    keep_fresh(view, target, &card);
    update(view, &finish(card).0)
}

/// The host draws `step` beside its spinner; a view that is gone, or a host
/// that refuses, does not stop the load.
fn progress(view: &str, step: Option<&str>) {
    let _ = ui::progress(view, step);
}

/// Loads the pull request in two waves into `view`. `progressive` draws the
/// header (with skeletons for the files and the checks) after the first
/// wave; a refresh leaves the old content until the one final update. A
/// failed pull request draws the failure (a failed refresh keeps the old
/// content and toasts) and clears the progress.
fn load_panel(view: &str, repo: &Repo, number: &str, progressive: bool) -> Result<(), Error> {
    let head = match api::load_head(repo, number, true) {
        Ok(head) => head,
        Err(_) if !progressive => {
            // A refresh that fails leaves the content already shown.
            progress(view, None);
            let _ = ui::toast(strings::REFRESH_FAILED, ui::ToastKind::Error);
            return Ok(());
        }
        Err(failure) => {
            let result = update(view, &panel::failed(&failure, repo, number));
            progress(view, None);
            return result;
        }
    };
    if progressive {
        let pr = api::shape(&head, None, true);
        update(view, &panel::partial(&pr, repo, number))?;
        progress(view, Some(&strings::loading_files(head.changed_files())));
    }
    let tail = api::load_tail(repo, number, &head, true);
    let pr = api::shape(&head, Some(&tail), true);
    let result = update(view, &panel::panel(&pr, tail.diff.as_deref(), repo, number));
    progress(view, None);
    result
}

/// Opens the panel, or shows the pull request in the one already open: at
/// once with a loading tree, then filled in as the data arrives.
fn open_panel(repo: &Repo, number: &str) -> Result<(), Error> {
    let tree = panel::loading(repo, number);
    let open = VIEWS.with(|views| views.panel.as_ref().map(|(view, ..)| view.clone()));
    let view = match open {
        Some(view) if ui::update(&view, &tree).is_ok() => view,
        _ => ui::open_panel(PANEL, &tree)?,
    };
    VIEWS.with(|views| views.panel = Some((view.clone(), repo.clone(), number.to_string())));
    progress(&view, Some(&strings::loading_pull_request(number)));
    load_panel(&view, repo, number, true)
}

fn refresh_panel(view: &str, repo: &Repo, number: &str) -> Result<(), Error> {
    VIEWS.with(|views| views.panel = Some((view.to_string(), repo.clone(), number.to_string())));
    progress(view, Some(strings::UPDATING));
    load_panel(view, repo, number, false)
}

/// The host's `refresh`: it names only the view, so this works from what
/// the instance remembers and does nothing when that is gone.
fn refresh(view: &str) -> Result<(), Error> {
    if poll_login(view)? {
        return Ok(());
    }
    let (link, panel) = VIEWS.with(|views| {
        let link = views
            .links
            .iter()
            .find(|(v, _)| v == view)
            .map(|(_, url)| url.clone());
        let panel = views.panel.clone().filter(|(v, ..)| v == view);
        (link, panel)
    });
    if let Some((_, repo, number)) = panel {
        return refresh_panel(view, &repo, &number);
    }
    match link.as_deref().and_then(target::parse) {
        Some(target) => {
            VIEWS.with(|views| views.links.retain(|(v, _)| v != view));
            show(view, &target, max_lines())
        }
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
