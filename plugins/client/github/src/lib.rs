//! GitHub: previews github.com links with the user's local
//! GitHub CLI, through the host's `exec` API. The plugin has no network
//! grant and never sees a token; every `gh` command it runs matches a shape
//! in `plugin.toml`. All of them are reads but four, which only a submit of
//! one of its panel's forms runs: a comment on a pull request, an approval
//! and a request for changes (the reply form), and a new issue (the issue
//! form, [`issue`]). The app asks the user about each of them in its own
//! confirmation window before `gh` runs; the plugin draws no confirmation.
//!
//! Clicks are handled without state: a node id carries what the click
//! needs ([`ids`]) and is checked again when it comes back. The only thing
//! kept in memory is which view shows which link, for the host's `refresh`
//! event, which names no node; losing it only stops a running workflow's
//! card from refreshing itself.

use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, FieldValue, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state};

mod cards;
mod gh;
mod ids;
mod issue;
mod markdown;
mod panel;
mod strings;
mod target;
mod time;

use cards::Card;
use gh::Review;
use ids::{Action, Post};
use panel::Notice;
use target::{Repo, Target};

const RENDERER: &str = "github";
const PANEL: &str = "pr";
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
}

plugin_state!(static VIEWS: Views = Views {
    links: Vec::new(),
    panel: None,
    issue: None,
    issue_repos: Vec::new(),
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
                submit_issue(&view, &submit.values)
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
                            post(&view, what, &repo, &number, text.unwrap_or_default())
                        }
                        // "Open on GitHub" sits in the same row of the form.
                        (None, Some(Action::Open(target))) => ui::open_url(&target.url()),
                        _ => Ok(()),
                    }
                }
                _ => Ok(()),
            },
            Event::Tab(tab) => {
                // The tree the host holds has every tab: it shows the picked
                // one by itself, and `gh` is not run again. Only Refresh and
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
        Action::CopyLogin => ui::copy(strings::LOGIN_COMMAND),
        Action::Open(target) => ui::open_url(&target.url()),
        Action::Load(target) => show(view, &target, max_lines()),
        Action::More(limit, target) => show(view, &target, limit),
        // Reached only through a submit, see `view_event`.
        Action::Compose(..) => Ok(()),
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

/// A submit of the reply form: posts the comment or the review with the
/// text of the form. An empty reply runs nothing; a request for changes
/// needs a text first; an approval takes one or none. The app asks the user
/// before `gh` runs: a no leaves the panel and the text as they are.
fn post(view: &str, what: Post, repo: &Repo, number: &str, text: &str) -> Result<(), Error> {
    let text = text.trim();
    let (result, done) = match what {
        Post::Reply if text.is_empty() => return Ok(()),
        Post::Reply => (gh::pr_comment(repo, number, text), strings::REPLY_POSTED),
        Post::Review(Review::RequestChanges) if text.is_empty() => {
            let notice = Notice::Warning(strings::WRITE_FIRST.to_string());
            return redraw_compose(view, repo, number, Some(&notice));
        }
        Post::Review(review) => (
            gh::pr_review(repo, number, review, Some(text)),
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
            let tree = panel_tree(repo, number);
            // The field leaves the view for a moment, so the host drops
            // the text that was just posted.
            let _ = ui::patch(view, ids::COMPOSE, &panel::compose_cleared().build());
            VIEWS.with(|views| {
                views.panel = Some((view.to_string(), repo.clone(), number.to_string()));
            });
            update(view, &tree)
        }
        // The form is drawn again with the reason above it; the host keeps
        // the typed text, because the field is the same.
        Err(failure) => redraw_compose(view, repo, number, Some(&panel::write_failure(&failure))),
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
/// the form and runs `gh issue create`, which the app asks about first. A
/// no, a refusal or a missing field draws the form again with a note and
/// with what the user typed.
fn submit_issue(view: &str, values: &[(String, FieldValue)]) -> Result<(), Error> {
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
    if pressed != ids::ISSUE_CREATE {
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
    let result = checked.and_then(|repo| {
        gh::issue_create(&repo, title, &draft.body).map_err(|failure| match failure {
            gh::Failure::Other(_) => Notice::Error(strings::ISSUE_NOT_CREATED_TEXT.to_string()),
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

/// Runs `gh` for the link and builds its card; a failure is a card too.
/// `limit` is how many lines of code to show.
fn load(target: &Target, limit: usize) -> Card {
    let url = target.url();
    let step = max_lines();
    let result = match target {
        Target::Pull { repo, number } => gh::pr_view(repo, number, gh::PR_CARD_FIELDS)
            .map(|pr| cards::pull(&pr, repo, number, &url)),
        Target::Issue { repo, number } => {
            gh::issue_view(repo, number).map(|issue| cards::issue(&issue, repo, number))
        }
        Target::Commit { repo, sha } => gh::api_repo(repo, &format!("commits/{sha}"))
            .map(|commit| cards::commit(&commit, repo, sha)),
        Target::Run { repo, id } => gh::api_repo(repo, &format!("actions/runs/{id}")).map(|run| {
            let jobs = gh::api_repo(repo, &format!("actions/runs/{id}/jobs")).ok();
            cards::run(&run, jobs.as_ref(), id)
        }),
        Target::Blob {
            repo,
            git_ref,
            path,
            ..
        } => {
            if toggle("show_code") {
                gh::file_at_ref(repo, git_ref, path)
                    .map(|bytes| cards::blob(target, Some(&bytes), limit, step))
            } else {
                Ok(cards::blob(target, None, limit, step))
            }
        }
        Target::Gist { id, .. } => gh::api_gist(id)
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
        let card = cards::failure(&gh::Failure::TooLarge, String::new());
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

fn panel_tree(repo: &Repo, number: &str) -> ViewTree {
    match gh::pr_view(repo, number, gh::PR_PANEL_FIELDS) {
        Ok(pr) => {
            let diff = gh::pr_diff(repo, number).ok();
            panel::panel(&pr, diff.as_deref(), repo, number)
        }
        Err(failure) => panel::failed(&failure, repo, number),
    }
}

/// Opens the panel, or shows the pull request in the one already open.
fn open_panel(repo: &Repo, number: &str) -> Result<(), Error> {
    let tree = panel_tree(repo, number);
    let open = VIEWS.with(|views| views.panel.as_ref().map(|(view, ..)| view.clone()));
    let view = match open {
        Some(view) if ui::update(&view, &tree).is_ok() => view,
        _ => ui::open_panel(PANEL, &tree)?,
    };
    VIEWS.with(|views| views.panel = Some((view, repo.clone(), number.to_string())));
    Ok(())
}

fn refresh_panel(view: &str, repo: &Repo, number: &str) -> Result<(), Error> {
    let tree = panel_tree(repo, number);
    VIEWS.with(|views| views.panel = Some((view.to_string(), repo.clone(), number.to_string())));
    update(view, &tree)
}

/// The host's `refresh`: it names only the view, so this works from what
/// the instance remembers and does nothing when that is gone.
fn refresh(view: &str) -> Result<(), Error> {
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
