//! Whiteboards: Excalidraw. Previews Excalidraw links as cards, opens them in
//! the app's web view (a panel or a window, macOS) or the browser, and starts
//! a live whiteboard from `/excalidraw`.
//!
//! The logic that does not need the host lives in [`link`], [`room`],
//! [`scene`] and [`thumb`]; [`cards`] builds the trees. A `#json=` link is
//! fetched from Excalidraw's JSON store by its id only, decrypted here with
//! the key from the link and drawn as an SVG thumbnail. The key is never
//! sent over the network or logged. Nothing polls, nothing is cached
//! and no timer is armed.
//!
//! Formats follow Excalidraw's MIT source: `packages/excalidraw/data/encode.ts`,
//! `packages/excalidraw/data/encryption.ts` and `excalidraw-app/data/index.ts`.

pub mod cards;
pub mod link;
pub mod room;
pub mod scene;
pub mod strings;
pub mod thumb;

use parla_client_plugin_sdk::host::http::{self, Method, Request};
use parla_client_plugin_sdk::host::ui::{self, ImageFormat, WindowSpec};
use parla_client_plugin_sdk::host::web::{self, Page};
use parla_client_plugin_sdk::renderer::Rendered;
use parla_client_plugin_sdk::types::{Context, ViewId};
use parla_client_plugin_sdk::view::Event;
use parla_client_plugin_sdk::{Error, Plugin, export, slash};

use cards::Action;
use link::Link;

const RENDERER: &str = "excalidraw";
const PANEL: &str = "board";
const SLASH: &str = "excalidraw";
/// Excalidraw's JSON store, `BACKEND_V2_GET` in its source.
const STORE: &str = "https://json.excalidraw.com/api/v2/";
const TIMEOUT_MS: u32 = 3_000;
/// A shared drawing never changes; a failed fetch is tried again sooner.
const CACHE_SETTLED: u32 = 3_600;
const CACHE_FAILURE: u32 = 60;
const WINDOW_SIZE: (u32, u32) = (1_100, 800);

pub struct Excalidraw;

impl Plugin for Excalidraw {
    fn render(view: ViewId, id: String, url: String, _context: Context) -> Result<Rendered, Error> {
        if id != RENDERER {
            return Err(Error::NotFound);
        }
        let link = link::parse(&url, None).ok_or(Error::NotFound)?;
        let (thumb, cache_seconds) = match &link {
            Link::Snapshot { id, key } => match thumbnail(&view, id, key) {
                true => (true, CACHE_SETTLED),
                false => (false, CACHE_FAILURE),
            },
            Link::Room { .. } => (false, CACHE_SETTLED),
        };
        Ok(Rendered {
            tree: cards::build(&link, thumb, web::available()),
            cache_seconds,
        })
    }

    fn view_event(_view: ViewId, event: Event) -> Result<(), Error> {
        let Event::Click(id) = event else {
            return Ok(());
        };
        let Some(action) = cards::parse_action(&id) else {
            return Ok(());
        };
        match action {
            Action::OpenPanel(link) => web::open_panel(PANEL, &page(&link)).map(drop),
            Action::OpenWindow(link) => web::open_window(&window(), &page(&link)).map(drop),
            Action::OpenBrowser(link) => ui::open_url(&cards::canonical(&link)),
        }
    }

    /// `/excalidraw`: a new live-room link in the composer, and the room in
    /// the panel where the host has a web view. The user presses Send.
    fn run_slash(
        _view: ViewId,
        name: String,
        _args: String,
        _context: Context,
    ) -> Result<slash::SlashResult, Error> {
        if name.trim_start_matches('/') != SLASH {
            return Err(Error::NotFound);
        }
        let room = room::new_room(room::os_random);
        let url = room.link(cards::ORIGIN);
        if web::available() {
            // The link is in the draft either way.
            let _ = web::open_panel(
                PANEL,
                &Page {
                    url: url.clone(),
                    title: strings::t("page-title"),
                    header: None,
                },
            );
        }
        Ok(slash::SlashResult::ReplaceDraft(url))
    }
}

fn page(link: &Link) -> Page {
    Page {
        url: cards::canonical(link),
        title: strings::t("page-title"),
        header: None,
    }
}

fn window() -> WindowSpec {
    WindowSpec {
        title: strings::t("page-title"),
        width: Some(WINDOW_SIZE.0),
        height: Some(WINDOW_SIZE.1),
    }
}

/// Fetches the encrypted scene by `id`, decrypts it with `key` and stores its
/// thumbnail on `view`. False on any failure: the card then has no image.
fn thumbnail(view: &str, id: &str, key: &str) -> bool {
    let request = Request {
        method: Method::Get,
        url: format!("{STORE}{id}"),
        headers: Vec::new(),
        body: None,
        timeout_ms: TIMEOUT_MS,
    };
    let Ok(response) = http::fetch(&request) else {
        return false;
    };
    if response.status != 200 {
        return false;
    }
    let Ok(scene) = scene::decode(&response.body, key) else {
        return false;
    };
    let thumb = thumb::render(&scene);
    ui::set_image(
        view,
        cards::THUMB_KEY,
        ImageFormat::Svg,
        thumb.svg.as_bytes(),
    )
    .is_ok()
}

export!(Excalidraw with [renderer, views, slash_commands]);

#[cfg(test)]
mod tests;
