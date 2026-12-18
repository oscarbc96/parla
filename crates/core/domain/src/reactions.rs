use std::sync::Arc;

use crate::ids::UserId;
use crate::rich::{EmojiRef, ImageRef};
use crate::{Member, Message};

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    pub emoji: EmojiRef,
    pub count: u32,
    pub users: Arc<[UserId]>,
    pub me: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomEmoji {
    pub shortcode: Arc<str>,
    pub image: ImageRef,
}

/// A tooltip lists at most this many names; the rest collapse into "and N others".
pub const MAX_TOOLTIP_NAMES: usize = 10;

/// What one pill shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Pill {
    pub emoji: EmojiRef,
    pub label: String,
    pub me: bool,
    /// Who reacted; their names are resolved when the tooltip opens.
    pub users: Arc<[UserId]>,
    /// Image of a custom emoji, when known.
    pub image: Option<ImageRef>,
    pub count: u32,
}

/// Glyph (or `:shortcode:` for custom emoji) of a reaction.
pub fn glyph(e: &EmojiRef) -> String {
    match &e.unicode {
        Some(u) => u.to_string(),
        None => format!(":{}:", e.shortcode),
    }
}

/// `"<glyph> <count>"`.
pub fn pill_label(r: &Reaction) -> String {
    format!("{} {}", glyph(&r.emoji), r.count)
}

/// Pills of `m` in provider order. `image` looks up the image of a custom
/// emoji by shortcode. Names of the reacting users are not resolved here: a
/// pill keeps the cheap `users` handle and [`tooltip_for`] builds the text
/// when the tooltip opens.
pub fn pills_of(m: &Message, image: impl Fn(&str) -> Option<ImageRef>) -> Vec<Pill> {
    m.reactions
        .iter()
        .map(|r| Pill {
            emoji: r.emoji.clone(),
            label: pill_label(r),
            me: r.me,
            users: r.users.clone(),
            image: if r.emoji.unicode.is_some() {
                None
            } else {
                image(&r.emoji.shortcode)
            },
            count: r.count,
        })
        .collect()
}

/// Tooltip text of a pill: the names of `users` (`member` resolves them),
/// capped by [`tooltip_text`].
pub fn tooltip_for<'a>(
    users: &[UserId],
    member: impl Fn(&UserId) -> Option<&'a Member>,
    l: &i18n::Localizer,
) -> String {
    let names: Vec<String> = users
        .iter()
        .map(|u| crate::timeline::user_name(member(u), l))
        .collect();
    tooltip_text(&names, l)
}

/// Up to [`MAX_TOOLTIP_NAMES`] names, then "and N others".
pub fn tooltip_text(names: &[String], l: &i18n::Localizer) -> String {
    if names.len() <= MAX_TOOLTIP_NAMES {
        return names.join(", ");
    }
    let rest = names.len() - MAX_TOOLTIP_NAMES;
    let shown = names[..MAX_TOOLTIP_NAMES].join(", ");
    let mut args = i18n::FluentArgs::new();
    args.set("names", shown);
    args.set("count", rest);
    l.format("i18n", "reactions-and-others", Some(&args))
        .into_owned()
}
