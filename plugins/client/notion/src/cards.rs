//! The preview cards: one view tree per page, built from what the Notion API
//! returned. The host draws the frame, the plugin name and the URL. Notion's
//! own colours are not used; chips follow the theme.

use parla_client_plugin_sdk::view::{
    Builder, ButtonLook, Tone, button, callout, caption, chip, column, heading, row, text,
};
use serde_json::Value;

use crate::api::Failure;
use crate::page;
use crate::target::Target;
use crate::{ids, strings, time};

/// Cache time for a page, which changes as people edit it.
pub const CACHE_LIVE: u32 = 60;
/// Cache time for a link that cannot be previewed.
pub const CACHE_SETTLED: u32 = 600;
/// Cache time for a failure, the host's minimum, so it is asked again soon.
pub const CACHE_FAILURE: u32 = 30;

/// A card and how long the host may keep it.
pub struct Card {
    pub tree: Builder,
    pub cache: u32,
}

impl Card {
    fn new(tree: Builder, cache: u32) -> Self {
        Self { tree, cache }
    }
}

pub fn cannot_preview() -> Card {
    Card::new(
        column().child(caption(strings::t("cannot-preview"))),
        CACHE_SETTLED,
    )
}

pub fn failure(failure: &Failure, retry: String) -> Card {
    let retry = button(retry, strings::t("retry"));
    let tree = match failure {
        Failure::NotSignedIn => column()
            .child(
                callout(Tone::Warning, strings::t("not-signed-in-text"))
                    .title(strings::t("not-signed-in-title")),
            )
            .child(
                row()
                    .child(button(ids::SIGN_IN, strings::t("sign-in")).look(ButtonLook::Primary))
                    .child(retry),
            ),
        Failure::Offline => column()
            .child(callout(Tone::Warning, strings::t("offline")))
            .child(row().child(retry)),
        Failure::TooMany(seconds) => column()
            .child(callout(Tone::Warning, strings::too_many(*seconds)))
            .child(row().child(retry)),
        Failure::TooLarge => column().child(callout(Tone::Info, strings::t("too-large"))),
        Failure::NotFound => column()
            .child(
                callout(Tone::Info, strings::t("not-found-text"))
                    .title(strings::t("not-found-title")),
            )
            .child(row().child(retry)),
        Failure::Forbidden => column()
            .child(callout(Tone::Warning, strings::t("forbidden")))
            .child(row().child(retry)),
        Failure::Refused(reason) => column()
            .child(callout(Tone::Danger, reason.clone()).title(strings::t("failed")))
            .child(row().child(retry)),
        Failure::Status(_) => column()
            .child(callout(Tone::Danger, strings::t("failed")))
            .child(row().child(retry)),
    };
    Card::new(tree, CACHE_FAILURE)
}

/// "Edited 3 hours ago by Marta Vidal", or just the time, or nothing.
pub fn edited_line(page: &Value, by: &str, now: Option<i64>) -> Option<String> {
    let when = time::relative(now, page::s(page, "last_edited_time"));
    (!when.is_empty()).then(|| strings::edited(&when, by))
}

/// The card of a page or a database row. `by` is the name of whoever edited
/// it last, empty when Notion gave none.
pub fn page(target: &Target, page: &Value, by: &str, now: Option<i64>) -> Card {
    let row_page = page::is_row(page);
    let mut tree = column()
        .child(caption(strings::kind_line(row_page)))
        .child(heading(page::heading(page)));
    if let Some(line) = edited_line(page, by, now) {
        tree = tree.child(text(line));
    }
    if row_page {
        let chips: Vec<String> =
            page::properties_with(page, page::CARD_PROPERTIES, page::chip_value)
                .into_iter()
                .map(|(name, value)| strings::property(&name, &value))
                .collect();
        if !chips.is_empty() {
            tree = tree.child(row().children(chips.into_iter().map(chip)));
        }
    }
    // The API's own link, when it is a Notion one; else the link as parsed.
    let api_url = page::s(page, "url");
    let url = if crate::target::parse(api_url).is_some() {
        api_url.to_string()
    } else {
        target.url()
    };
    let tree = tree.child(
        row()
            .child(button(ids::open(&url), strings::t("open-in-browser")))
            .child(button(ids::panel(&target.url()), strings::t("open-panel"))),
    );
    Card::new(tree, CACHE_LIVE)
}
