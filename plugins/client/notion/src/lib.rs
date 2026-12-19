//! Notion previewer: previews notion.so page and database row links over
//! Notion's REST API with the user's own internal integration token, and has
//! three panels: the sign-in steps (`login`; the integration token is a secret
//! setting filled in Settings), the page in full (`page`, with a comment) and
//! the new row form (`new-row`, opened from a message's menu or the `/notion`
//! slash command). The plugin has a network grant for
//! `api.notion.com` and `www.notion.so` and never runs a local program. Every
//! write needs a second press in the plugin's own confirmation step before it
//! reaches the network.
//!
//! Clicks are handled without state: a node id carries what the click needs
//! ([`ids`]) and is checked again when it comes back. The only things kept
//! are what the one panel shows (its view, the page or the databases its
//! forms use), which the forms' clicks need (losing it only stops a write),
//! and a small fixed-size list of user names. Nothing refreshes on a timer.

use parla_client_plugin_sdk::host::{self, LogLevel, composer, ui};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::slash::SlashResult;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, FieldValue, SubmitEvent, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export, plugin_state};

mod api;
mod cards;
mod ids;
mod page;
mod panel;
mod strings;
mod target;
mod time;

use cards::Card;
use ids::{Action, Write};
use panel::{Fields, Notice};
use target::Target;

const RENDERER: &str = "notion";

/// What the one panel shows, with what its forms need to write.
enum Screen {
    None,
    Login,
    Page {
        /// The page's dashed id.
        id: String,
        /// Its title once it is loaded; `None` while loading or failed.
        title: Option<String>,
    },
    /// The new row form.
    New(NewRow),
}

/// What the new row form writes with.
struct NewRow {
    /// The databases the picker offers, as `(id, title)`.
    databases: Vec<(String, String)>,
    /// The link to the message, for the database's URL property.
    link: Option<String>,
    /// Opened by the slash command: the new page's link goes into the
    /// composer.
    composer: bool,
}

struct Shown {
    view: Option<ViewId>,
    panel: &'static str,
    screen: Screen,
    /// What the confirmation step last asked about: the write and the value
    /// (the database) named in its question.
    asked: Option<(Write, String)>,
}

plugin_state!(static SHOWN: Shown = Shown {
    view: None,
    panel: ids::LOGIN_PANEL,
    screen: Screen::None,
    asked: None,
});

pub struct NotionPreviewer;

impl Plugin for NotionPreviewer {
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
        if id == ids::SAVE_MESSAGE_ACTION {
            Ok(())
        } else {
            Err(Error::NotFound)
        }
    }

    fn run_slash(
        _view: ViewId,
        name: String,
        args: String,
        _context: Context,
    ) -> Result<SlashResult, Error> {
        if name.trim_start_matches('/') != ids::SLASH_NAME {
            return Err(Error::NotFound);
        }
        from_draft(&args)?;
        Ok(SlashResult::None)
    }

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        match event {
            Event::Click(node) => click(&view, &node),
            Event::Submit(submit) => submit_form(&view, &submit),
            Event::Refresh => {
                let id = SHOWN.with(|shown| match &shown.screen {
                    Screen::Page { id, .. } if shown.view.as_ref() == Some(&view) => {
                        Some(id.clone())
                    }
                    _ => None,
                });
                match id {
                    Some(id) => reload_page(&view, &id),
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

export!(NotionPreviewer with [renderer, views, message_actions, slash_commands]);

/// Opens the new row panel with the text typed after the command, or else
/// what is in the composer. Its link goes back into the composer.
fn from_draft(typed: &str) -> Result<(), Error> {
    let typed = typed.trim();
    let text = if typed.is_empty() {
        composer::draft().unwrap_or_default()
    } else {
        typed.to_string()
    };
    open_new_row(&panel::NewDraft::from_text(&text), None, true)
}

fn click(view: &str, node: &str) -> Result<(), Error> {
    match ids::parse(node) {
        Some(Action::Open(url)) => ui::open_url(&url),
        Some(Action::Load(target)) => {
            let (tree, _) = finish(load(&target));
            ui::update(view, &tree)
        }
        Some(Action::SignIn) => show_login(),
        Some(Action::Panel(target)) => open_page(&target.id),
        Some(Action::RefreshPage) => {
            let id = SHOWN.with(|shown| match &shown.screen {
                Screen::Page { id, .. } => Some(id.clone()),
                _ => None,
            });
            match id {
                Some(id) => reload_page(view, &id),
                None => Ok(()),
            }
        }
        Some(Action::OpenTokenPage) => ui::open_url(panel::TOKEN_URL),
        Some(Action::CheckLogin) => update_panel(view, login_tree()),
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
        SHOWN.with(|shown| {
            shown.screen = screen;
            shown.asked = None;
        });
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
                shown.asked = None;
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

/// The sign-in panel for what Settings holds now: the steps when there is no
/// token, the steps with Notion's refusal when it does not take the token, or
/// the signed-in view when it does.
fn login_tree() -> view::Builder {
    api::forget_users();
    let token = match api::token() {
        Ok(token) => token,
        Err(api::Failure::NotSignedIn) => {
            let notice = Notice::Warning(strings::t("login-missing"));
            return panel::login(panel::Login::Note(&notice));
        }
        Err(failure) => return login_failed(&failure),
    };
    match api::bot(&token) {
        Ok(name) => panel::login(panel::Login::SignedIn { name: &name }),
        Err(failure) => login_failed(&failure),
    }
}

fn login_failed(failure: &api::Failure) -> view::Builder {
    let text = match failure {
        api::Failure::NotSignedIn => strings::t("login-rejected"),
        other => panel::failure_text(other),
    };
    let notice = Notice::error("login-not-saved", text);
    panel::login(panel::Login::Note(&notice))
}

fn show_login() -> Result<(), Error> {
    let tree = login_tree().build();
    show(ids::LOGIN_PANEL, &tree, Screen::Login).map(drop)
}

fn open_page(id: &str) -> Result<(), Error> {
    let loading = panel::page_loading().build();
    let screen = Screen::Page {
        id: id.to_string(),
        title: None,
    };
    match show(ids::PAGE_PANEL, &loading, screen)? {
        Some(view) => reload_page(&view, id),
        None => Ok(()),
    }
}

/// Reads the page again and draws it in `view`.
fn reload_page(view: &str, id: &str) -> Result<(), Error> {
    let (tree, title) = match api::page(id) {
        Ok(data) => {
            // A page body that cannot be read is an empty body, not an error.
            let (blocks, more_blocks) = api::blocks(id).unwrap_or_default();
            let by = api::user_name(page::edited_by(&data)).unwrap_or_default();
            let tree = panel::page_panel(&panel::PageView {
                page: &data,
                blocks: &blocks,
                more_blocks,
                edited_by: &by,
                now: time::now(),
            });
            (tree, Some(page::title(&data)))
        }
        Err(failure) => (panel::page_failed(&failure), None),
    };
    SHOWN.with(|shown| {
        if shown.view.as_deref() == Some(view) {
            shown.screen = Screen::Page {
                id: id.to_string(),
                title,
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
        ids::MESSAGE_ACTION_FORM => message_action(values),
        form => match ids::write_of(form) {
            Some((write, confirmed)) => write_submit(view, write, confirmed, values),
            None => Ok(()),
        },
    }
}

/// The message action: opens the new row panel with the message.
fn message_action(values: &[(String, FieldValue)]) -> Result<(), Error> {
    if text_of(values, ids::MESSAGE_ACTION_ID) != ids::SAVE_MESSAGE_ACTION
        && choice_of(values, ids::MESSAGE_ACTION_ID) != ids::SAVE_MESSAGE_ACTION
    {
        return Ok(());
    }
    let draft = panel::NewDraft::from_text(text_of(values, ids::MESSAGE_TEXT));
    let link = panel::usable_link(text_of(values, ids::MESSAGE_LINK)).map(str::to_string);
    open_new_row(&draft, link, false)
}

/// Lists the databases and opens the new row panel with `draft`. Without a
/// token it opens the sign-in panel instead.
fn open_new_row(
    draft: &panel::NewDraft,
    link: Option<String>,
    composer: bool,
) -> Result<(), Error> {
    let fields = draft.fields();
    let (databases, notice) = match api::databases() {
        Ok(databases) => (databases, None),
        Err(api::Failure::NotSignedIn) => return show_login(),
        Err(failure) => (
            Vec::new(),
            Some(Notice::error(
                "new-not-created",
                panel::failure_text(&failure),
            )),
        ),
    };
    let tree = panel::new_row(&databases, &fields, notice.as_ref()).build();
    let screen = Screen::New(NewRow {
        databases,
        link,
        composer,
    });
    show(ids::NEW_ROW_PANEL, &tree, screen).map(drop)
}

/// What a write form submitted.
fn fields_of(write: Write, values: &[(String, FieldValue)]) -> Fields {
    match write {
        Write::Comment => Fields {
            text: text_of(values, ids::COMMENT_BODY).to_string(),
            ..Fields::default()
        },
        Write::NewRow => Fields {
            text: text_of(values, ids::NEW_TITLE).to_string(),
            choice: choice_of(values, ids::NEW_DATABASE).to_string(),
            body: text_of(values, ids::NEW_BODY).to_string(),
        },
    }
}

/// What a write needs from the panel on screen.
struct Ctx {
    /// The page being commented on, as `(id, title)`.
    page: Option<(String, String)>,
    databases: Vec<(String, String)>,
    link: Option<String>,
    composer: bool,
}

/// What the panel on screen knows, when `write` belongs to it.
fn context_of(write: Write) -> Option<Ctx> {
    SHOWN.with(|shown| match (&shown.screen, write) {
        (
            Screen::Page {
                id,
                title: Some(title),
            },
            Write::Comment,
        ) => Some(Ctx {
            page: Some((id.clone(), title.clone())),
            databases: Vec::new(),
            link: None,
            composer: false,
        }),
        (Screen::New(new), Write::NewRow) => Some(Ctx {
            page: None,
            databases: new.databases.clone(),
            link: new.link.clone(),
            composer: new.composer,
        }),
        _ => None,
    })
}

/// `Err(Some(notice))` asks the user for something first.
fn check(write: Write, fields: &Fields, ctx: &Ctx) -> Result<(), Notice> {
    match write {
        Write::Comment => {
            if fields.text.trim().is_empty() {
                Err(Notice::Warning(strings::t("comment-first")))
            } else if fields.text.trim().chars().count() > panel::MAX_COMMENT_CHARS {
                Err(Notice::Warning(strings::t("comment-too-long")))
            } else {
                Ok(())
            }
        }
        Write::NewRow => {
            if !ctx.databases.iter().any(|(id, _)| *id == fields.choice) {
                Err(Notice::Warning(strings::t("new-database-first")))
            } else if panel::first_line(&fields.text).is_empty() {
                Err(Notice::Warning(strings::t("new-title-first")))
            } else {
                Ok(())
            }
        }
    }
}

fn title_of(ctx: &Ctx) -> String {
    match ctx.page.as_ref() {
        Some((_, title)) if !title.trim().is_empty() => title.clone(),
        _ => strings::t("no-title"),
    }
}

fn slot_form_for(write: Write, ctx: &Ctx, fields: &Fields, notice: Option<&Notice>) -> ViewTree {
    panel::slot_form(write, &ctx.databases, fields, notice).build()
}

/// The first press asks (no request); the second one writes.
fn write_submit(
    view: &str,
    write: Write,
    confirmed: bool,
    values: &[(String, FieldValue)],
) -> Result<(), Error> {
    let Some(ctx) = context_of(write) else {
        return Ok(());
    };
    let fields = fields_of(write, values);
    let button = pressed(values);
    let slot = write.slot();
    if confirmed && button == write.back() {
        SHOWN.with(|shown| shown.asked = None);
        return patch_node(view, &slot, &slot_form_for(write, &ctx, &fields, None));
    }
    let wanted = if confirmed { write.go() } else { write.ask() };
    if button != wanted {
        return Ok(());
    }
    match check(write, &fields, &ctx) {
        Err(notice) => patch_node(
            view,
            &slot,
            &slot_form_for(write, &ctx, &fields, Some(&notice)),
        ),
        Ok(()) if !confirmed || !was_asked(write, &fields) => {
            SHOWN.with(|shown| shown.asked = Some((write, fields.choice.clone())));
            let tree = panel::slot_confirm(write, &title_of(&ctx), &ctx.databases, &fields).build();
            patch_node(view, &slot, &tree)
        }
        Ok(()) => perform(view, write, &ctx, &fields),
    }
}

/// Whether the question on screen named this value. A comment's question
/// names no value; a new row must not be written into a database the user
/// was not asked about, which a select changed after the question would be.
fn was_asked(write: Write, fields: &Fields) -> bool {
    write == Write::Comment
        || SHOWN.with(|shown| {
            shown
                .asked
                .as_ref()
                .is_some_and(|(asked, choice)| *asked == write && *choice == fields.choice)
        })
}

fn perform(view: &str, write: Write, ctx: &Ctx, fields: &Fields) -> Result<(), Error> {
    SHOWN.with(|shown| shown.asked = None);
    let outcome = match write {
        Write::Comment => {
            let id = ctx
                .page
                .as_ref()
                .map(|(id, _)| id.as_str())
                .unwrap_or_default();
            api::comment_create(id, fields.text.trim()).map(|()| None)
        }
        Write::NewRow => api::create_row(
            &fields.choice,
            &panel::first_line(&fields.text),
            fields.body.trim(),
            ctx.link.as_deref(),
        )
        .map(Some),
    };
    match outcome {
        Err(failure) => {
            let title = if write == Write::NewRow {
                "new-not-created"
            } else {
                "not-sent"
            };
            let notice = Notice::error(title, panel::failure_text(&failure));
            patch_node(
                view,
                &write.slot(),
                &slot_form_for(write, ctx, fields, Some(&notice)),
            )
        }
        Ok(Some(created)) => {
            let _ = ui::toast(&strings::t("new-created"), ui::ToastKind::Success);
            // The composer is only there while the slash command runs, so a
            // refusal is expected and only means the link is shown instead.
            let inserted =
                ctx.composer && !created.url.is_empty() && composer::insert(&created.url).is_ok();
            SHOWN.with(|shown| shown.screen = Screen::None);
            update_panel(view, panel::new_created(&created, inserted))
        }
        Ok(None) => {
            let _ = ui::toast(&strings::t("done-comment"), ui::ToastKind::Success);
            patch_node(view, &write.slot(), &panel::slot_empty(write).build())?;
            match &ctx.page {
                Some((id, _)) => reload_page(view, id),
                None => Ok(()),
            }
        }
    }
}

fn load(target: &Target) -> Card {
    match api::page(&target.id) {
        Ok(data) => {
            let by = api::user_name(page::edited_by(&data)).unwrap_or_default();
            cards::page(target, &data, &by, time::now())
        }
        Err(failure) => cards::failure(&failure, ids::retry(&target.url())),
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
