//! The preview cards. A button id is `verb|url` and carries the canonical
//! link, because the host may drop the plugin instance between drawing a card
//! and the click on it; the link is parsed again when the click comes back.

use parla_client_plugin_sdk::view::{
    ButtonLook, ViewTree, button, caption, card, column, image, label, row,
};

use crate::link::Link;
use crate::strings;

/// The only origin the web capability grants.
pub const ORIGIN: &str = "https://excalidraw.com";
/// The key `ui.set-image` is given and the card's image names.
pub const THUMB_KEY: &str = "thumb";

pub const OPEN_PANEL: &str = "open-panel";
pub const OPEN_WINDOW: &str = "open-window";
pub const OPEN_BROWSER: &str = "open-browser";

/// The link on the granted origin, whichever host the message used.
pub fn canonical(link: &Link) -> String {
    match link {
        Link::Snapshot { id, key } => format!("{ORIGIN}/#json={id},{key}"),
        Link::Room { id, key } => format!("{ORIGIN}/#room={id},{key}"),
    }
}

/// What a button id means.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    OpenPanel(Link),
    OpenWindow(Link),
    OpenBrowser(Link),
}

/// The action of a clicked id; `None` for anything that is not one of ours or
/// whose link is not an excalidraw.com link.
pub fn parse_action(id: &str) -> Option<Action> {
    let (verb, url) = id.split_once('|')?;
    let link = crate::link::parse(url, None)?;
    // Only the canonical origin is ever opened.
    if canonical(&link) != url {
        return None;
    }
    match verb {
        OPEN_PANEL => Some(Action::OpenPanel(link)),
        OPEN_WINDOW => Some(Action::OpenWindow(link)),
        OPEN_BROWSER => Some(Action::OpenBrowser(link)),
        _ => None,
    }
}

/// A card for `link`. `thumb` says a thumbnail was stored under
/// [`THUMB_KEY`]; `web` says the host can open panels and windows.
pub fn build(link: &Link, thumb: bool, web: bool) -> ViewTree {
    let (title, text) = match link {
        Link::Snapshot { .. } => (strings::t("snapshot-title"), strings::t("snapshot-text")),
        Link::Room { .. } => (strings::t("room-title"), strings::t("room-text")),
    };
    let url = canonical(link);
    let mut body = column().child(label(title));
    if thumb {
        body = body.child(image(format!("view:{THUMB_KEY}"), strings::t("thumb-alt")));
    }
    body = body.child(caption(text));
    let mut actions = row();
    if web {
        actions = actions
            .child(
                button(format!("{OPEN_PANEL}|{url}"), strings::t("open-panel"))
                    .look(ButtonLook::Primary),
            )
            .child(button(
                format!("{OPEN_WINDOW}|{url}"),
                strings::t("open-window"),
            ));
    }
    let browser = button(
        format!("{OPEN_BROWSER}|{url}"),
        strings::t("open-in-browser"),
    );
    actions = actions.child(if web {
        browser.look(ButtonLook::Ghost)
    } else {
        browser
    });
    card().child(body.child(actions)).build()
}
