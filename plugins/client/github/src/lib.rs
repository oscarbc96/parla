//! GitHub previewer: previews github.com links over GitHub's REST API, with
//! the user's own device-flow sign-in ([`login`]). The plugin has an
//! `http` grant for `api.github.com` and `github.com`, and never runs a local
//! program. Reads are GETs, plus one GraphQL POST for the viewed marks. The
//! writes (a comment, an approval,
//! a request for changes and a new issue; the More menu's merge, close,
//! convert to draft and re-run) need a second press in the
//! plugin's own confirmation step before they reach the network.
//!
//! Clicks are handled without state: a node id carries what the click
//! needs ([`ids`]) and is checked again when it comes back. The only things
//! kept in memory are which view shows which link and the device flow the
//! sign-in panel is polling, both for the host's `refresh` event, which
//! names no node; losing them only stops a refresh or a poll.

use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::host::storage;
use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::host::{self, LogLevel};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, FieldValue, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state};
use std::collections::HashMap;

mod actions;
mod api;
mod cards;
mod graphql;
mod ids;
mod issue;
mod login;
mod markdown;
mod panel;
mod permissions;
mod strings;
mod target;
mod time;
mod window;

use api::Review;
use cards::Card;
use ids::{Action, MenuAction, Post};
use login::Poll;
use panel::Notice;
use permissions::Allowed;
use target::{Repo, Target};
use window::{WindowState, WindowTab};

const RENDERER: &str = "github";
const PANEL: &str = "pr";
const LOGIN_PANEL: &str = "login";
/// Seconds between refreshes of a running workflow's card.
const REFRESH_SECONDS: u32 = 15;
const DEFAULT_MAX_LINES: usize = 40;
/// Most link views remembered for `refresh`.
const MAX_REMEMBERED: usize = 64;

/// An open pull request window: what it shows, and the data its clicks use.
struct WindowEntry {
    view: ViewId,
    repo: Repo,
    number: String,
    tab: WindowTab,
    state: WindowState,
    data: panel::PanelData,
    /// Why the pull request could not be loaded: the window shows that and
    /// its Retry, and `data` is empty until a retry works.
    failed: Option<api::Failure>,
}

/// Which view shows what, for the `refresh` event only.
#[derive(Default)]
struct Views {
    links: Vec<(ViewId, String)>,
    /// The repository cards whose README is open, so a later render of the
    /// same view does not shorten it.
    expanded: Vec<(ViewId, String)>,
    panel: Option<(ViewId, Repo, String)>,
    /// What the panel (or the window) shows, for the clicks that only change
    /// what is drawn. One at a time; a click that finds it gone loads again.
    data: Option<(Repo, String, panel::PanelData)>,
    /// The open windows: at most 2, one per pull request.
    windows: Vec<WindowEntry>,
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
    expanded: Vec::new(),
    panel: None,
    data: None,
    windows: Vec::new(),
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
        let parsed = target::parse(&url);
        // Canonical on both sides: the link may be written another way.
        let expanded = parsed.as_ref().is_some_and(|target| {
            let url = target.url();
            VIEWS.with(|views| views.expanded.iter().any(|e| e.0 == view && e.1 == url))
        });
        let card = match parsed {
            None if target::is_two_segments(&url) => cards::nothing(),
            None => cards::cannot_preview(),
            Some(target) if !expanded && !toggle("auto_expand") => cards::collapsed(&target),
            Some(target) => {
                let card = load(&target, max_lines(), expanded);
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
        if is_window(&view) {
            return window_event(&view, event);
        }
        match event {
            Event::Click(node) if node == ids::ISSUE_CLOSE => close(&view),
            Event::Click(node) if node == ids::MENU_CANCEL => {
                patch_slot(&view, &panel::menu_slot_empty().build())
            }
            Event::Change(change) => match (change.node.as_str(), &change.value) {
                (ids::FILE_SELECT, FieldValue::Choice(value)) => match ids::parse(value) {
                    Some(Action::File(repo, number, index)) => {
                        show_file(&view, &repo, &number, |_| index)
                    }
                    _ => Ok(()),
                },
                (node, FieldValue::Toggle(viewed)) => match ids::parse(node) {
                    Some(Action::Viewed(repo, number, path)) => {
                        set_viewed(&view, &repo, &number, &path, *viewed)
                    }
                    _ => Ok(()),
                },
                _ => Ok(()),
            },
            Event::Click(node) => match ids::parse(&node) {
                // Only a submit of the reply form posts.
                Some(Action::Compose(..)) | None => Ok(()),
                Some(action) => act(&view, action),
            },
            // A click or Enter on a pull request or issue card's body.
            Event::Select(select) => match ids::parse(&select.node) {
                Some(action @ (Action::OpenPanel(..) | Action::Open(_))) => act(&view, action),
                _ => Ok(()),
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
                    let text = text_of(&submit.values, ids::BODY).unwrap_or_default();
                    match ids::post_of(pressed(&submit.values)) {
                        Some(what) => ask_to_post(&view, what, &repo, &number, text),
                        None => Ok(()),
                    }
                }
                Some(Action::ConfirmCompose(repo, number, what)) => {
                    let text = text_of(&submit.values, ids::BODY).unwrap_or_default();
                    if pressed(&submit.values) == ids::POST_CONFIRM {
                        post(&view, what, &repo, &number, text)
                    } else {
                        redraw_compose(&view, &repo, &number, None)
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
                    views.windows.retain(|w| w.view != view);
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
        Action::Readme(expanded, target) => show_readme(view, &target, expanded),
        Action::OpenWindow(repo, number) => open_window(&repo, &number),
        Action::File(repo, number, index) => show_file(view, &repo, &number, |_| index),
        Action::FileStep(repo, number, index, next) => show_file(view, &repo, &number, |count| {
            if next {
                (index + 1) % count
            } else {
                (index + count - 1) % count
            }
        }),
        // A Viewed box is a change event, never a click.
        Action::Viewed(..) => Ok(()),
        Action::Menu(repo, number, item) => menu(view, &repo, &number, item),
        Action::MenuConfirm(repo, number, item) => menu_confirmed(view, &repo, &number, item),
        Action::Review(repo, number, review) => {
            ask_to_post(view, Post::Review(review), &repo, &number, "")
        }
        Action::CopyLink(target) => ui::copy(&target.url()),
        // Only the window has the action.
        Action::BackToPanel(..) | Action::RerunJob(..) | Action::RerunJobConfirm(..) => Ok(()),
        Action::CopySha(sha) => copy_sha(&sha),
        // Reached only through a submit, see `view_event`.
        Action::Compose(..) | Action::ConfirmCompose(..) => Ok(()),
    }
}

/// Draws `tree` in the slot above the tabs. A view that is gone, or one that
/// has no slot, needs nothing.
fn patch_slot(view: &str, tree: &ViewTree) -> Result<(), Error> {
    patch_node(view, ids::MENU_SLOT, tree)
}

/// Draws `tree` in the node `node` of `view`. A view that is gone, or one
/// that has no such node, needs nothing; a tree the host refuses is logged
/// (it is a bug in the tree, not something the user can fix).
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

/// The panel's data for this pull request, loaded again (and the view drawn
/// again) when the instance no longer has it.
fn have_data(view: &str, repo: &Repo, number: &str) -> bool {
    let held = VIEWS.with(|views| {
        views
            .data
            .as_ref()
            .is_some_and(|(r, n, _)| r == repo && n == number)
    });
    if !held {
        let _ = refresh_panel(view, repo, number);
    }
    held
}

/// Shows another file of the Files tab: `pick` gets the file count and gives
/// the index. Only that tab is drawn again.
fn show_file(
    view: &str,
    repo: &Repo,
    number: &str,
    pick: impl FnOnce(usize) -> usize,
) -> Result<(), Error> {
    if !have_data(view, repo, number) {
        return Ok(());
    }
    let tree = VIEWS.with(|views| {
        let (_, _, data) = views.data.as_mut()?;
        let count = data.file_count();
        if count == 0 {
            return None;
        }
        data.selected = pick(count).min(count - 1);
        Some(panel::files_tree(data, repo, number))
    });
    match tree {
        Some(tree) => patch_files(view, &tree),
        None => Ok(()),
    }
}

fn patch_files(view: &str, tree: &ViewTree) -> Result<(), Error> {
    patch_node(view, ids::FILES_PANE, tree)
}

/// The Viewed box of the shown file. GitHub keeps the state; the panel
/// follows it only once GitHub took it.
fn set_viewed(
    view: &str,
    repo: &Repo,
    number: &str,
    path: &str,
    viewed: bool,
) -> Result<(), Error> {
    if !have_data(view, repo, number) {
        return Ok(());
    }
    let node = VIEWS.with(|views| {
        let (_, _, data) = views.data.as_ref()?;
        Some(cards::s(&data.pr, "node_id").to_string())
    });
    let Some(node) = node.filter(|node| !node.is_empty()) else {
        return Ok(());
    };
    match api::set_viewed(&node, path, viewed) {
        Ok(()) => {
            let tree = VIEWS.with(|views| {
                let (_, _, data) = views.data.as_mut()?;
                data.viewed.insert(path.to_string(), viewed);
                Some(panel::files_tree(data, repo, number))
            });
            match tree {
                Some(tree) => patch_files(view, &tree),
                None => Ok(()),
            }
        }
        Err(failure) => {
            let _ = ui::toast(&actions::notice_text(&failure), ui::ToastKind::Error);
            // Draw the box as GitHub has it.
            let tree = VIEWS.with(|views| {
                let (_, _, data) = views.data.as_ref()?;
                Some(panel::files_tree(data, repo, number))
            });
            match tree {
                Some(tree) => patch_files(view, &tree),
                None => Ok(()),
            }
        }
    }
}

/// A confirmed re-run that has no failed run to start (it ended since the
/// menu was drawn): says so and clears the step.
fn nothing_to_run(view: &str) -> Result<(), Error> {
    let _ = ui::toast(&strings::t("pr-note-no-failed"), ui::ToastKind::Warning);
    patch_slot(view, &panel::menu_slot_empty().build())
}

/// What the pull request `view` shows allows, when this instance still has
/// it: a button drawn before a change may no longer apply.
fn allowed_in(view: &str, repo: &Repo, number: &str) -> Option<Allowed> {
    VIEWS.with(|views| {
        if let Some(w) = views.windows.iter().find(|w| w.view == view) {
            return Some(w.data.allowed());
        }
        views
            .data
            .as_ref()
            .filter(|(r, n, _)| r == repo && n == number)
            .map(|(_, _, data)| data.allowed())
    })
}

/// Whether a post is known to be no longer allowed.
fn refused(view: &str, what: Post, repo: &Repo, number: &str) -> bool {
    allowed_in(view, repo, number).is_some_and(|allowed| match what {
        Post::Reply => !allowed.comment,
        Post::Review(_) => !allowed.review,
    })
}

/// A More menu item: copying the branch name runs at once; the others draw
/// their confirmation step above the tabs first.
fn menu(view: &str, repo: &Repo, number: &str, item: MenuAction) -> Result<(), Error> {
    if !have_data(view, repo, number)
        || !allowed_in(view, repo, number).is_some_and(|a| a.menu(item))
    {
        return Ok(());
    }
    let facts = VIEWS.with(|views| {
        views
            .data
            .as_ref()
            .map(|(_, _, data)| actions::facts(data))
            .unwrap_or_default()
    });
    if !item.writes() {
        ui::copy(&facts.head)?;
        let _ = ui::toast(&strings::t("pr-branch-copied"), ui::ToastKind::Success);
        return Ok(());
    }
    patch_slot(
        view,
        &panel::confirm_menu(repo, number, item, &facts.base).build(),
    )
}

/// The confirmation step's button: the write, a toast, and the panel drawn
/// again from GitHub.
fn menu_confirmed(view: &str, repo: &Repo, number: &str, item: MenuAction) -> Result<(), Error> {
    if !have_data(view, repo, number) {
        return Ok(());
    }
    if !allowed_in(view, repo, number).is_some_and(|a| a.menu(item)) {
        return patch_slot(view, &panel::menu_slot_empty().build());
    }
    let facts = VIEWS.with(|views| {
        views
            .data
            .as_ref()
            .map(|(_, _, data)| actions::facts(data))
            .unwrap_or_default()
    });
    let Some((result, done)) = actions::run_menu(repo, number, item, &facts) else {
        return nothing_to_run(view);
    };
    if actions::toast_result(&result, &strings::t(done)) {
        refresh_panel(view, repo, number)
    } else {
        patch_slot(view, &panel::menu_slot_empty().build())
    }
}

/// The diff mode the user chose, kept in the plugin's storage.
fn stored_split() -> bool {
    matches!(
        storage::get(&storage::Scope::Global, window::DIFF_MODE_KEY),
        Ok(Some(bytes)) if bytes == b"split"
    )
}

fn is_window(view: &str) -> bool {
    VIEWS.with(|views| views.windows.iter().any(|w| w.view == view))
}

fn window_spec(number: &str) -> ui::WindowSpec {
    ui::WindowSpec {
        title: strings::panel_heading(number, ""),
        width: Some(1200),
        height: Some(800),
    }
}

/// Pop out: the pull request in a window of its own. The same pull request
/// shows in the window already open for it; at most two windows are open.
fn open_window(repo: &Repo, number: &str) -> Result<(), Error> {
    let existing = VIEWS.with(|views| {
        views
            .windows
            .iter()
            .find(|w| w.repo == *repo && w.number == number)
            .map(|w| w.view.clone())
    });
    let data = match load_data(repo, number) {
        Ok(data) => data,
        Err(failure) => {
            if existing.is_some() {
                toast_failure(Some(&failure));
                return Ok(());
            }
            // The window opens with the reason and a Retry that draws the
            // window, so it is one of the open windows from the start.
            let tree = panel::failed(&failure, repo, number);
            let entry = |view: ViewId| WindowEntry {
                view,
                repo: repo.clone(),
                number: number.to_string(),
                tab: WindowTab::default(),
                state: WindowState::default(),
                data: panel::PanelData::new(
                    serde_json::Value::Null,
                    None,
                    Vec::new(),
                    HashMap::new(),
                ),
                failed: Some(failure.clone()),
            };
            return opened(ui::open_window(&window_spec(number), &tree), entry);
        }
    };
    if let Some(view) = existing {
        if set_window_data(&view, data.clone()).is_ok() {
            return Ok(());
        }
        // The host closed it without telling: open a new one.
        VIEWS.with(|views| views.windows.retain(|w| w.view != view));
    }
    let mut state = WindowState {
        diff_split: stored_split(),
        viewed: data.viewed.clone(),
        ..WindowState::default()
    };
    let tab = WindowTab::default();
    // The first tab is read before the window opens; the others when shown.
    if let Some(need) = window::need(&data, tab, &state) {
        let (loaded, failure) = window::fetch(repo, number, &need);
        toast_failure(failure.as_ref());
        state.apply(loaded);
    }
    let tree = window::build(&data, repo, number, tab, &state);
    let entry = |view: ViewId| WindowEntry {
        view,
        repo: repo.clone(),
        number: number.to_string(),
        tab,
        state,
        data,
        failed: None,
    };
    opened(ui::open_window(&window_spec(number), &tree), entry)
}

/// A window the host opened is one of ours; one it refused (two are open
/// already) says so.
fn opened(
    result: Result<ViewId, Error>,
    entry: impl FnOnce(ViewId) -> WindowEntry,
) -> Result<(), Error> {
    match result {
        Ok(view) => {
            VIEWS.with(|views| views.windows.push(entry(view)));
            Ok(())
        }
        Err(Error::Limit(_)) => {
            let _ = ui::toast(&strings::t("pr-window-limit"), ui::ToastKind::Warning);
            Ok(())
        }
        Err(other) => Err(other),
    }
}

/// Draws `data` in the window `view`, keeping its tab and file.
fn set_window_data(view: &str, data: panel::PanelData) -> Result<(), Error> {
    VIEWS.with(|views| {
        if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
            w.state.viewed = data.viewed.clone();
            w.failed = None;
            // What the lazy tabs read is old now: the shown one is read again.
            w.state.forget_loaded();
            w.data = data;
        }
    });
    load_needed(view);
    redraw_window(view)
}

fn toast_failure(failure: Option<&api::Failure>) {
    if let Some(failure) = failure {
        let _ = ui::toast(&actions::notice_text(failure), ui::ToastKind::Error);
    }
}

/// Reads what the shown tab of the window still needs, once.
fn load_needed(view: &str) {
    let job = VIEWS.with(|views| {
        views.windows.iter().find(|w| w.view == view).and_then(|w| {
            if w.failed.is_some() {
                return None;
            }
            window::need(&w.data, w.tab, &w.state)
                .map(|need| (w.repo.clone(), w.number.clone(), need))
        })
    });
    let Some((repo, number, need)) = job else {
        return;
    };
    let (loaded, failure) = window::fetch(&repo, &number, &need);
    toast_failure(failure.as_ref());
    VIEWS.with(|views| {
        if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
            w.state.apply(loaded);
        }
    });
}

fn redraw_window(view: &str) -> Result<(), Error> {
    let tree = VIEWS.with(|views| {
        views
            .windows
            .iter()
            .find(|w| w.view == view)
            .map(|w| match &w.failed {
                Some(failure) => panel::failed(failure, &w.repo, &w.number),
                None => window::build(&w.data, &w.repo, &w.number, w.tab, &w.state),
            })
    });
    match tree {
        Some(tree) => ui::update(view, &tree),
        None => Ok(()),
    }
}

fn window_target(view: &str) -> Option<(Repo, String)> {
    VIEWS.with(|views| {
        views
            .windows
            .iter()
            .find(|w| w.view == view)
            .map(|w| (w.repo.clone(), w.number.clone()))
    })
}

fn window_facts(view: &str) -> actions::Facts {
    VIEWS.with(|views| {
        views
            .windows
            .iter()
            .find(|w| w.view == view)
            .map(|w| actions::facts(&w.data))
            .unwrap_or_default()
    })
}

/// Loads the pull request again into the window.
fn reload_window(view: &str) -> Result<(), Error> {
    let Some((repo, number)) = window_target(view) else {
        return Ok(());
    };
    match load_data(&repo, &number) {
        Ok(data) => set_window_data(view, data),
        Err(failure) => {
            let _ = ui::toast(&actions::notice_text(&failure), ui::ToastKind::Error);
            Ok(())
        }
    }
}

/// Everything a click, change or tab in a pull request window asks for.
fn window_event(view: &str, event: Event) -> Result<(), Error> {
    let Some((repo, number)) = window_target(view) else {
        return Ok(());
    };
    match event {
        Event::Click(node) if node == ids::MENU_CANCEL => {
            patch_slot(view, &panel::menu_slot_empty().build())
        }
        Event::Click(node) => match ids::parse(&node) {
            Some(Action::Menu(_, _, item)) => window_menu(view, &repo, &number, item),
            Some(Action::MenuConfirm(_, _, item)) => {
                window_menu_confirmed(view, &repo, &number, item)
            }
            Some(Action::Review(_, _, review))
                if refused(view, Post::Review(review), &repo, &number) =>
            {
                Ok(())
            }
            Some(Action::Review(_, _, review)) => patch_slot(
                view,
                &panel::confirm_slot(&repo, &number, Post::Review(review)).build(),
            ),
            // The Retry of a window that could not load the pull request.
            Some(Action::RefreshPanel(..)) => reload_window(view),
            Some(Action::BackToPanel(..)) => {
                open_panel(&repo, &number)?;
                close(view)
            }
            Some(Action::CopyLink(target)) => {
                ui::copy(&target.url())?;
                let _ = ui::toast(&strings::t("pr-link-copied"), ui::ToastKind::Success);
                Ok(())
            }
            Some(Action::Open(target)) => ui::open_url(&target.url()),
            Some(Action::CopySha(sha)) => copy_sha(&sha),
            Some(Action::RerunJob(..) | Action::RerunJobConfirm(..))
                if !allowed_in(view, &repo, &number).is_some_and(|a| a.rerun) =>
            {
                Ok(())
            }
            Some(Action::RerunJob(_, _, job)) => {
                patch_slot(view, &panel::confirm_rerun_job(&repo, &number, job).build())
            }
            Some(Action::RerunJobConfirm(_, _, job)) => {
                let (result, done) = actions::run_rerun_job(&repo, job);
                let ok = actions::toast_result(&result, &strings::t(done));
                let _ = patch_slot(view, &panel::menu_slot_empty().build());
                if ok { reload_window(view) } else { Ok(()) }
            }
            _ => Ok(()),
        },
        Event::Change(change) => match (change.node.as_str(), &change.value) {
            (ids::DIFF_MODE, FieldValue::Choice(mode)) => {
                let split = mode == "split";
                let _ = storage::set(
                    &storage::Scope::Global,
                    window::DIFF_MODE_KEY,
                    if split { b"split" } else { b"unified" },
                );
                VIEWS.with(|views| {
                    if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
                        w.state.diff_split = split;
                    }
                });
                redraw_window(view)
            }
            (node, FieldValue::Toggle(viewed)) => match ids::parse(node) {
                Some(Action::Viewed(_, _, path)) => window_set_viewed(view, &path, *viewed),
                _ => Ok(()),
            },
            _ => Ok(()),
        },
        Event::Select(select) if select.node == ids::FILES_TREE => {
            VIEWS.with(|views| {
                if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
                    w.state.selected_file = Some(select.index as usize);
                }
            });
            redraw_window(view)
        }
        Event::Select(select) if select.node == ids::CHECKS_LIST => {
            VIEWS.with(|views| {
                if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
                    w.state.selected_check = Some(select.index as usize);
                }
            });
            load_needed(view);
            redraw_window(view)
        }
        Event::Check(check) if check.node == ids::FILES_TREE => {
            let path = VIEWS.with(|views| {
                views
                    .windows
                    .iter()
                    .find(|w| w.view == view)
                    .and_then(|w| w.data.diff.as_ref())
                    .and_then(|files| files.get(check.index as usize))
                    .map(|file| file.path.clone())
            });
            match path {
                Some(path) => window_set_viewed(view, &path, check.checked),
                None => Ok(()),
            }
        }
        Event::Tab(tab) => {
            VIEWS.with(|views| {
                if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
                    w.tab = WindowTab::from_index(tab.index);
                }
            });
            // Before the read, which blocks: the tab row's control is the
            // new tab's while it loads.
            redraw_window(view)?;
            load_needed(view);
            redraw_window(view)
        }
        Event::Submit(submit) => match ids::parse(&submit.form) {
            // The reply form of the Conversation tab: the same two steps as
            // the panel's.
            Some(Action::Compose(..)) => {
                let text = text_of(&submit.values, ids::BODY).unwrap_or_default();
                match ids::post_of(pressed(&submit.values)) {
                    Some(what) => ask_to_post(view, what, &repo, &number, text),
                    None => Ok(()),
                }
            }
            Some(Action::ConfirmCompose(_, _, what)) => {
                window_confirmed(view, what, &repo, &number, &submit.values)
            }
            _ => Ok(()),
        },
        Event::Refresh => reload_window(view),
        Event::Closed => {
            VIEWS.with(|views| views.windows.retain(|w| w.view != view));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The text of the field `id` in a submit's values.
fn text_of<'a>(values: &'a [(String, FieldValue)], id: &str) -> Option<&'a str> {
    values.iter().find_map(|(node, value)| match value {
        FieldValue::Text(text) if node == id => Some(text.as_str()),
        _ => None,
    })
}

/// The button the host names last in a submit's values, after the fields.
fn pressed(values: &[(String, FieldValue)]) -> &str {
    match values.last() {
        Some((node, FieldValue::Toggle(true))) => node.as_str(),
        _ => "",
    }
}

/// The confirmation step of a post in the window: from the slot above the
/// tabs (the header's Approve and Request changes, field `slot-body`) or
/// from the Conversation tab's reply form (field `body`). Post posts the
/// text that is in the field; anything else leaves it as it was.
fn window_confirmed(
    view: &str,
    what: Post,
    repo: &Repo,
    number: &str,
    values: &[(String, FieldValue)],
) -> Result<(), Error> {
    let slot_text = text_of(values, ids::SLOT_BODY);
    let from_slot = slot_text.is_some();
    let text = slot_text
        .or_else(|| text_of(values, ids::BODY))
        .unwrap_or_default()
        .trim();
    if pressed(values) != ids::POST_CONFIRM {
        return if from_slot {
            patch_slot(view, &panel::menu_slot_empty().build())
        } else {
            redraw_compose(view, repo, number, None)
        };
    }
    if refused(view, what, repo, number) {
        return Ok(());
    }
    match what {
        Post::Reply if text.is_empty() => return Ok(()),
        Post::Review(Review::RequestChanges) if text.is_empty() => {
            return if from_slot {
                let _ = ui::toast(&strings::t("write-first"), ui::ToastKind::Warning);
                Ok(())
            } else {
                let notice = Notice::Warning(strings::t("write-first").to_string());
                redraw_compose(view, repo, number, Some(&notice))
            };
        }
        _ => {}
    }
    let (result, done) = match what {
        Post::Reply => (
            api::pr_comment(repo, number, text),
            strings::t("reply-posted"),
        ),
        Post::Review(review) => actions::run_review(repo, number, review, text),
    };
    match result {
        Ok(()) => {
            let _ = ui::toast(&done, ui::ToastKind::Success);
            // The field leaves the view for a moment, so the host drops the
            // text that was just posted.
            let _ = patch_node(view, ids::COMPOSE, &panel::compose_cleared().build());
            let _ = patch_slot(view, &panel::menu_slot_empty().build());
            reload_window(view)
        }
        Err(failure) if from_slot => {
            let _ = ui::toast(&actions::notice_text(&failure), ui::ToastKind::Error);
            patch_slot(view, &panel::menu_slot_empty().build())
        }
        Err(failure) => redraw_compose(view, repo, number, Some(&panel::write_failure(&failure))),
    }
}

/// The Copy button of a commit: its sha goes to the clipboard.
fn copy_sha(sha: &str) -> Result<(), Error> {
    ui::copy(sha)?;
    let _ = ui::toast(&strings::t("pr-sha-copied"), ui::ToastKind::Success);
    Ok(())
}

/// A More menu item in the window: copying the branch name runs at once;
/// the others ask above the tabs first.
fn window_menu(view: &str, repo: &Repo, number: &str, item: MenuAction) -> Result<(), Error> {
    if !allowed_in(view, repo, number).is_some_and(|a| a.menu(item)) {
        return Ok(());
    }
    let facts = window_facts(view);
    if !item.writes() {
        ui::copy(&facts.head)?;
        let _ = ui::toast(&strings::t("pr-branch-copied"), ui::ToastKind::Success);
        return Ok(());
    }
    patch_slot(
        view,
        &panel::confirm_menu(repo, number, item, &facts.base).build(),
    )
}

fn window_menu_confirmed(
    view: &str,
    repo: &Repo,
    number: &str,
    item: MenuAction,
) -> Result<(), Error> {
    if !allowed_in(view, repo, number).is_some_and(|a| a.menu(item)) {
        return patch_slot(view, &panel::menu_slot_empty().build());
    }
    let facts = window_facts(view);
    let Some((result, done)) = actions::run_menu(repo, number, item, &facts) else {
        return nothing_to_run(view);
    };
    if actions::toast_result(&result, &strings::t(done)) {
        reload_window(view)
    } else {
        patch_slot(view, &panel::menu_slot_empty().build())
    }
}

/// A Viewed box or tree check of the window: GitHub keeps the state, and the
/// window follows it once GitHub took it.
fn window_set_viewed(view: &str, path: &str, viewed: bool) -> Result<(), Error> {
    let node = window_facts(view).node;
    if node.is_empty() {
        return Ok(());
    }
    match api::set_viewed(&node, path, viewed) {
        Ok(()) => VIEWS.with(|views| {
            if let Some(w) = views.windows.iter_mut().find(|w| w.view == view) {
                w.state.viewed.insert(path.to_string(), viewed);
            }
        }),
        Err(failure) => {
            let _ = ui::toast(&actions::notice_text(&failure), ui::ToastKind::Error);
        }
    }
    redraw_window(view)
}

/// Draws the reply form again in place. A view that is gone, or one that
/// shows no form any more, needs no redraw.
fn redraw_compose(
    view: &str,
    repo: &Repo,
    number: &str,
    notice: Option<&Notice>,
) -> Result<(), Error> {
    let allowed = allowed_in(view, repo, number).unwrap_or(Allowed {
        comment: true,
        ..Allowed::default()
    });
    let tree = panel::compose(repo, number, &allowed, notice).build();
    patch_node(view, ids::COMPOSE, &tree)
}

/// A submit of the reply form: checks it and draws the confirmation step.
/// An empty reply runs nothing; a request for changes needs a text first;
/// an approval takes one or none.
fn ask_to_post(view: &str, what: Post, repo: &Repo, number: &str, text: &str) -> Result<(), Error> {
    let text = text.trim();
    if refused(view, what, repo, number) {
        return Ok(());
    }
    match what {
        Post::Reply if text.is_empty() => return Ok(()),
        Post::Review(Review::RequestChanges) if text.is_empty() => {
            let notice = Notice::Warning(strings::t("write-first").to_string());
            return redraw_compose(view, repo, number, Some(&notice));
        }
        _ => {}
    }
    let tree = panel::confirm(repo, number, what).build();
    patch_node(view, ids::COMPOSE, &tree)
}

/// The confirmation's Post button: posts the comment or the review with the
/// text of the field.
fn post(view: &str, what: Post, repo: &Repo, number: &str, text: &str) -> Result<(), Error> {
    let text = text.trim();
    if refused(view, what, repo, number) {
        return Ok(());
    }
    if matches!(what, Post::Reply) && text.is_empty() {
        return Ok(());
    }
    if matches!(what, Post::Review(Review::RequestChanges)) && text.is_empty() {
        let notice = Notice::Warning(strings::t("write-first"));
        return redraw_compose(view, repo, number, Some(&notice));
    }
    progress(view, Some(&strings::t("posting")));
    let (result, done) = match what {
        Post::Reply => (
            api::pr_comment(repo, number, text),
            strings::t("reply-posted"),
        ),
        Post::Review(review) => (
            api::pr_review(repo, number, review, Some(text)),
            match review {
                Review::Approve => strings::t("pr-approved"),
                Review::RequestChanges => strings::t("changes-requested"),
            },
        ),
    };
    match result {
        Ok(()) => {
            // The toast is extra: the panel below shows the result too.
            let _ = ui::toast(&done, ui::ToastKind::Success);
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
        None => Err(warn(&strings::t("issue-repo-first"))),
        Some(_) if title.is_empty() => Err(warn(&strings::t("issue-title-first"))),
        Some(_) if draft.body.trim().is_empty() => Err(warn(&strings::t("issue-body-first"))),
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
            api::Failure::Status(_) => {
                Notice::Error(strings::t("issue-not-created-text").to_string())
            }
            other => panel::write_failure(&other),
        })
    });
    match result {
        Ok(url) => {
            // The toast is extra: the panel shows the result too.
            let _ = ui::toast(&strings::t("issue-created"), ui::ToastKind::Success);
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
            let _ = ui::toast(&strings::t("login-signed-in-title"), ui::ToastKind::Success);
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
/// `limit` is how many lines of code to show, `expanded` whether a
/// repository's README is open.
fn load(target: &Target, limit: usize, expanded: bool) -> Card {
    let url = target.url();
    let step = max_lines();
    let result = match target {
        Target::Repo { repo } => match load_repo(repo, expanded) {
            Ok(card) => Ok(card),
            // An open README does not shrink to the plain link: say why.
            Err(failure) if expanded => {
                return cards::failure(&failure, ids::readme(true, &url));
            }
            Err(failure @ api::Failure::NotSignedIn) => Err(failure),
            // Private, gone or over the rate limit: the plain link stays.
            Err(_) => Ok(cards::nothing()),
        },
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

fn load_repo(repo: &Repo, expanded: bool) -> Result<Card, api::Failure> {
    let info = api::repo_view(repo)?;
    // A short card without its README is still a card; an open one is not.
    let readme = match api::readme(repo) {
        Err(failure) if expanded => return Err(failure),
        readme => readme.ok().flatten(),
    };
    Ok(cards::repository(&info, repo, readme.as_deref(), expanded))
}

/// Draws a repository card again with its README whole or short. When GitHub
/// does not answer now, the card says so and its Retry asks again.
fn show_readme(view: &str, target: &Target, expanded: bool) -> Result<(), Error> {
    let Target::Repo { repo } = target else {
        return Ok(());
    };
    let url = target.url();
    let card = match load_repo(repo, expanded) {
        Ok(card) => {
            VIEWS.with(|views| {
                views.expanded.retain(|e| e.0 != view);
                if expanded {
                    if views.expanded.len() >= MAX_REMEMBERED {
                        views.expanded.remove(0);
                    }
                    views.expanded.push((view.to_string(), url));
                }
            });
            card
        }
        Err(failure) => cards::failure(&failure, ids::readme(expanded, &url)),
    };
    update(view, &finish(card).0)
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
    let card = load(target, limit, false);
    keep_fresh(view, target, &card);
    update(view, &finish(card).0)
}

/// The host draws `step` beside its spinner; a view that is gone, or a host
/// that refuses, does not stop the load.
fn progress(view: &str, step: Option<&str>) {
    let _ = ui::progress(view, step);
}

/// Loads everything the panel and the window show, in the two waves and
/// then the extras. Only a failed pull request is a failure.
fn load_data(repo: &Repo, number: &str) -> Result<panel::PanelData, api::Failure> {
    let head = api::load_head(repo, number, true)?;
    let tail = api::load_tail(repo, number, &head, true);
    let pr = api::shape(&head, Some(&tail), true);
    let mut data = panel::PanelData::new(pr, tail.diff.as_deref(), Vec::new(), HashMap::new());
    load_extras(repo, number, &mut data);
    Ok(data)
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
            let _ = ui::toast(&strings::t("refresh-failed"), ui::ToastKind::Error);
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
        let mut data = panel::PanelData::new(pr, None, Vec::new(), HashMap::new());
        data.pending = true;
        update(view, &panel::partial(&data, repo, number))?;
        progress(view, Some(&strings::loading_files(head.changed_files())));
    }
    let tail = api::load_tail(repo, number, &head, true);
    let pr = api::shape(&head, Some(&tail), true);
    let mut data = panel::PanelData::new(pr, tail.diff.as_deref(), Vec::new(), HashMap::new());
    // The same pull request keeps its file across a refresh.
    VIEWS.with(|views| {
        if let Some((r, n, old)) = &views.data
            && r == repo
            && n == number
        {
            data.selected = old.selected;
        }
    });
    let result = if progressive {
        // Draw what the two waves gave, then add the extras.
        let shown = show_panel(view, repo, number, &data);
        if shown.is_ok() {
            load_extras(repo, number, &mut data);
            if !data.comments.is_empty() || !data.viewed.is_empty() || data.viewer.is_some() {
                let _ = show_panel(view, repo, number, &data);
            }
        }
        shown
    } else {
        // The old content stays until this one update.
        load_extras(repo, number, &mut data);
        show_panel(view, repo, number, &data)
    };
    progress(view, None);
    result
}

/// The inline review comments, the viewed marks and who the user is to the
/// pull request are extras: without one the panel still opens, offering less.
fn load_extras(repo: &Repo, number: &str, data: &mut panel::PanelData) {
    data.comments = api::review_comments(repo, number).unwrap_or_default();
    let node = cards::s(&data.pr, "node_id").to_string();
    (data.viewed, data.viewer) = if node.is_empty() {
        Default::default()
    } else {
        api::viewed_files(&node).unwrap_or_default()
    };
}

/// Remembers `data` (the window and the file picker read it) and draws it.
fn show_panel(view: &str, repo: &Repo, number: &str, data: &panel::PanelData) -> Result<(), Error> {
    let tree = panel::panel(data, repo, number);
    VIEWS.with(|views| views.data = Some((repo.clone(), number.to_string(), data.clone())));
    update(view, &tree)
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
    progress(view, Some(&strings::t("updating")));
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
