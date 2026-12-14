//! Shared channels and people from other organisations: the globe mark after a
//! channel name (sidebar row, header) and the organisation label beside a
//! person's name (message author, direct message header, profile).

use gpui::{
    Hsla, InteractiveElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, div,
};

use std::sync::Mutex;

use domain::Member;
use i18n::{LanguageIdentifier, Localizer};

/// The two localised texts of this module for one locale.
struct Texts {
    locale: LanguageIdentifier,
    /// "External": a person from another organisation whose name is unknown.
    person: SharedString,
    /// "Shared with other organisations": the globe's label.
    channel: SharedString,
}

/// The texts for the active locale, localised once and reused by every row and
/// header render (a clone of a `SharedString` shares its buffer). One entry,
/// replaced when the locale changes, so it never grows.
static TEXTS: Mutex<Option<Texts>> = Mutex::new(None);

fn text_of(l: &Localizer, pick: impl FnOnce(&Texts) -> &SharedString) -> SharedString {
    let mut slot = TEXTS.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_none_or(|t| &t.locale != l.locale()) {
        *slot = Some(Texts {
            locale: l.locale().clone(),
            person: t!(l, "person-external").into_owned().into(),
            channel: t!(l, "shared-channel-label").into_owned().into(),
        });
    }
    pick(slot.as_ref().expect("just filled")).clone()
}

/// The globe's label and tooltip, "Shared with other organisations".
pub fn shared_label(l: &Localizer) -> SharedString {
    text_of(l, |t| &t.channel)
}

/// The label of a person from another organisation: its name, else the
/// localised "External". `None` for a person of the own organisation.
/// The "External" text is localised once per locale (see `TEXTS`).
pub fn org_label(member: Option<&Member>, l: &Localizer) -> Option<SharedString> {
    let m = member.filter(|m| m.external)?;
    Some(match m.org.as_ref().filter(|o| !o.is_empty()) {
        Some(org) => SharedString::from(org.clone()),
        None => text_of(l, |t| &t.person),
    })
}

/// The globe after a shared channel's name. `selector` is its debug selector;
/// the label is its accessible name and tooltip (nothing is told by the glyph
/// alone).
pub fn shared_mark(
    id: impl Into<gpui::ElementId>,
    selector: impl FnOnce() -> String + 'static,
    label: SharedString,
    size: gpui::Pixels,
    color: Hsla,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(selector)
        .flex_none()
        .role(gpui::Role::Image)
        .aria_label(label.clone())
        .tooltip(crate::reactions::tooltip_shared(label))
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Globe)
                .size(size)
                .color(color),
        )
}
