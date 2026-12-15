//! Linear previewer: previews linear.app issue, project and cycle links over
//! Linear's GraphQL API with the user's own personal API key. The plugin has
//! a network grant for `api.linear.app` and `linear.app`, never runs a local
//! program and only reads.
//!
//! Clicks are handled without state: a node id carries what the click needs
//! ([`ids`]) and is checked again when it comes back. Nothing is cached and
//! nothing refreshes on a timer.

use parla_client_plugin_sdk::host::ui;
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::{self, Event, ViewTree};
use parla_client_plugin_sdk::{Error, Plugin, export};

mod api;
mod cards;
mod graphql;
mod ids;
mod strings;
mod target;

use cards::Card;
use ids::Action;
use target::Target;

const RENDERER: &str = "linear";

pub struct LinearPreviewer;

impl Plugin for LinearPreviewer {
    fn render(_view: ViewId, id: String, url: String, _context: Context) -> Result<Rendered, Error> {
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

    fn view_event(view: ViewId, event: Event) -> Result<(), Error> {
        let Event::Click(node) = event else {
            return Ok(());
        };
        match ids::parse(&node) {
            Some(Action::Open(url)) => ui::open_url(&url),
            Some(Action::Load(target)) => {
                let (tree, _) = finish(load(&target));
                ui::update(&view, &tree)
            }
            // The key panel arrives with the sign-in phase.
            Some(Action::SignIn) | None => Ok(()),
        }
    }
}

export!(LinearPreviewer with [renderer, views]);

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
