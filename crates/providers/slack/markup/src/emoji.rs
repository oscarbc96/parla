//! Emoji shortcodes: standard (unicode from `emojis`) or custom.
//!
//! Slack names emoji with the iamcal/emoji-data names (`thinking_face`,
//! `man-shrugging`, `flag-es`); the `emojis` crate, and so the picker and
//! composer, use gemoji names (`thinking`, `man_shrugging`, `es`). The static
//! tables in `emoji_table` translate in both directions. In the core a standard
//! emoji's canonical shortcode is its first gemoji shortcode, so an inbound
//! reaction and a picker choice are the same chip ([`reaction_ref`]); text
//! keeps the shortcode it was written with ([`emoji_ref`]).

use crate::emoji_table::{BY_EMOJI, BY_NAME};
use domain::EmojiRef;
use emojis::SkinTone;

/// Fully qualified unicode of a Slack emoji name.
fn unicode_of_name(name: &str) -> Option<&'static str> {
    BY_NAME
        .binary_search_by(|(n, _)| (*n).cmp(name))
        .ok()
        .map(|i| BY_NAME[i].1)
}

/// The primary Slack name of an emoji, whether or not `unicode` carries U+FE0F.
fn slack_name_of(unicode: &str) -> Option<&'static str> {
    BY_EMOJI
        .binary_search_by(|(k, _)| k.chars().cmp(unicode.chars().filter(|c| *c != '\u{FE0F}')))
        .ok()
        .map(|i| BY_EMOJI[i].1)
}

/// Parse a shortcode as used in text (`thumbsup`) or in reactions
/// (`+1::skin-tone-3`). Surrounding colons are ignored.
pub fn emoji_ref(name: &str) -> EmojiRef {
    let name = name.trim_matches(':');
    let (base, tone) = match name.split_once("::skin-tone-") {
        Some((b, t)) => (b, parse_tone(t.trim_end_matches(':'))),
        None => (name, None),
    };
    build(base, tone)
}

/// Like [`emoji_ref`] for a reaction or status emoji, with the canonical
/// shortcode (the emoji's first gemoji shortcode), so `thumbsup`, `+1` and a
/// picker choice are one chip. Custom emoji keep their name, even a gemoji one.
pub fn reaction_ref(name: &str) -> EmojiRef {
    let mut e = emoji_ref(name);
    let code = e
        .unicode
        .as_deref()
        .and_then(emojis::get)
        .map(|g| g.with_skin_tone(SkinTone::Default).unwrap_or(g))
        .and_then(emojis::Emoji::shortcode);
    if let Some(code) = code {
        e.shortcode = code.into();
    }
    e
}

/// The name Slack wants for a reaction or status emoji: `name`, or
/// `name::skin-tone-N` with Slack's tone (domain tone plus one). A standard
/// emoji gets its Slack (iamcal) name; custom emoji keep theirs.
pub fn slack_emoji_name(e: &EmojiRef) -> String {
    let name = slack_base_name(e);
    match e.skin_tone {
        Some(t) => format!("{name}::skin-tone-{}", t + 1),
        None => name,
    }
}

/// The name comes from the glyph (any tone reduced to the default one), never from
/// the shortcode: gemoji and Slack reuse a few names for different emoji
/// (`umbrella`, `email`, `calendar`). Only an emoji with no glyph (custom, or
/// unknown to the table) is sent under its shortcode.
fn slack_base_name(e: &EmojiRef) -> String {
    let named = e.unicode.as_deref().and_then(|u| {
        let base = emojis::get(u).map(|g| g.with_skin_tone(SkinTone::Default).unwrap_or(g));
        slack_name_of(base.map_or(u, emojis::Emoji::as_str))
    });
    named.map_or_else(|| e.shortcode.to_string(), str::to_string)
}

/// Slack tones run 2 (light) to 6 (dark); the domain's run 1 to 5, so this
/// returns the domain tone.
pub(crate) fn parse_tone(s: &str) -> Option<u8> {
    s.parse::<u8>()
        .ok()
        .filter(|n| (2..=6).contains(n))
        .map(|n| n - 1)
}

pub(crate) fn build(base: &str, tone: Option<u8>) -> EmojiRef {
    let slack = unicode_of_name(base);
    // A name Slack does not list is a custom emoji, even if gemoji has it.
    let found = slack.and_then(emojis::get);
    let unicode = match found {
        Some(e) => {
            let toned = tone.and_then(|n| e.with_skin_tone(tone_of(n)));
            Some(toned.unwrap_or(e).as_str().into())
        }
        // Known to Slack but not to `emojis`: the table's glyph, untoned.
        None => slack.map(Into::into),
    };
    EmojiRef {
        shortcode: base.into(),
        unicode,
        skin_tone: tone,
    }
}

/// Domain tone 1 (light) to 5 (dark).
fn tone_of(n: u8) -> SkinTone {
    match n {
        1 => SkinTone::Light,
        2 => SkinTone::MediumLight,
        3 => SkinTone::Medium,
        4 => SkinTone::MediumDark,
        _ => SkinTone::Dark,
    }
}

pub(crate) fn is_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'+' | b'-' | b'\'')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_sorted_and_unique() {
        for w in BY_NAME.windows(2) {
            assert!(
                w[0].0.as_bytes() < w[1].0.as_bytes(),
                "{} {}",
                w[0].0,
                w[1].0
            );
        }
        for w in BY_EMOJI.windows(2) {
            assert!(
                w[0].0.as_bytes() < w[1].0.as_bytes(),
                "{:?} {:?}",
                w[0].0,
                w[1].0
            );
        }
        assert!(BY_EMOJI.iter().all(|(k, _)| !k.contains('\u{FE0F}')));
        // Every primary name is a listed name.
        for (_, n) in BY_EMOJI {
            assert!(unicode_of_name(n).is_some(), "{n}");
        }
    }
}
