//! Emoji shortcodes: standard (unicode from `emojis`) or custom.

use domain::EmojiRef;
use emojis::SkinTone;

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

/// The name Slack wants for a reaction or status emoji: `name`, or
/// `name::skin-tone-N` with Slack's tone (domain tone plus one).
pub fn slack_emoji_name(e: &EmojiRef) -> String {
    match e.skin_tone {
        Some(t) => format!("{}::skin-tone-{}", e.shortcode, t + 1),
        None => e.shortcode.to_string(),
    }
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
    let found = emojis::get_by_shortcode(base);
    let unicode = found.map(|e| {
        let toned = tone.and_then(|n| e.with_skin_tone(tone_of(n)));
        toned.unwrap_or(e).as_str().into()
    });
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
