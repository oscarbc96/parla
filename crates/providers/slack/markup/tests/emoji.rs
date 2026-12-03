//! Slack (iamcal) emoji names against the gemoji names the core uses.

use domain::{Block, EmojiRef, Inline};
use slack_markup::{emoji_ref, parse_mrkdwn, reaction_ref, slack_emoji_name};

fn standard(shortcode: &str, unicode: &str, tone: Option<u8>) -> EmojiRef {
    EmojiRef {
        shortcode: shortcode.into(),
        unicode: Some(unicode.into()),
        skin_tone: tone,
    }
}

#[test]
fn slack_names_that_gemoji_spells_differently_resolve() {
    for (name, glyph) in [
        ("thinking_face", "\u{1f914}"),
        ("hugging_face", "\u{1f917}"),
        ("rolling_on_the_floor_laughing", "\u{1f923}"),
        ("face_with_rolling_eyes", "\u{1f644}"),
        ("man-shrugging", "\u{1f937}\u{200d}\u{2642}\u{fe0f}"),
        ("woman-facepalming", "\u{1f926}\u{200d}\u{2640}\u{fe0f}"),
        ("flag-es", "\u{1f1ea}\u{1f1f8}"),
    ] {
        assert_eq!(emoji_ref(name).unicode.as_deref(), Some(glyph), "{name}");
        assert_eq!(reaction_ref(name).unicode.as_deref(), Some(glyph), "{name}");
    }
}

#[test]
fn mrkdwn_shows_a_slack_named_emoji_as_its_glyph() {
    let m = parse_mrkdwn("hm :thinking_face: ok :man-shrugging::skin-tone-3:");
    let Some(Block::Paragraph(inlines)) = m.blocks.first() else {
        panic!("no paragraph in {m:?}")
    };
    let glyphs: Vec<Option<String>> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Emoji(e) => Some(e.unicode.as_deref().map(str::to_string)),
            _ => None,
        })
        .collect();
    assert_eq!(glyphs.len(), 2, "{m:?}");
    assert_eq!(glyphs[0].as_deref(), Some("\u{1f914}"));
    assert!(glyphs[1].is_some());
}

#[test]
fn reaction_names_are_canonical_and_aliases_collapse() {
    let a = reaction_ref("thinking_face");
    assert_eq!(&*a.shortcode, "thinking");
    assert_eq!(reaction_ref("thumbsup"), reaction_ref("+1"));
    assert_eq!(&*reaction_ref("+1").shortcode, "+1");
    // Text keeps the name it was written with.
    assert_eq!(&*emoji_ref("thinking_face").shortcode, "thinking_face");
    // Custom emoji keep their name and have no glyph.
    assert_eq!(
        reaction_ref("party-blob"),
        EmojiRef {
            shortcode: "party-blob".into(),
            unicode: None,
            skin_tone: None
        }
    );
}

#[test]
fn a_custom_emoji_named_like_a_gemoji_one_stays_custom() {
    for name in ["rofl", "hugs", "thinking", "roll_eyes"] {
        let custom = EmojiRef {
            shortcode: name.into(),
            unicode: None,
            skin_tone: None,
        };
        assert_eq!(emoji_ref(name), custom, "{name}");
        assert_eq!(reaction_ref(name), custom, "{name}");
        assert_eq!(slack_emoji_name(&custom), name);
    }
}

#[test]
fn the_name_comes_from_the_glyph_not_the_shortcode() {
    // gemoji names that Slack gives to another emoji.
    for code in [
        "ok_woman",
        "guardsman",
        "man_with_turban",
        "umbrella",
        "snowman",
        "email",
        "satellite",
        "calendar",
    ] {
        let g = emojis::get_by_shortcode(code).expect(code);
        let sent = slack_emoji_name(&standard(code, g.as_str(), None));
        assert_eq!(
            emoji_ref(&sent).unicode.as_deref(),
            Some(g.as_str()),
            "{code} sent as {sent}"
        );
    }
}

#[test]
fn outbound_names_are_the_slack_names() {
    assert_eq!(
        slack_emoji_name(&standard("thinking", "\u{1f914}", None)),
        "thinking_face"
    );
    assert_eq!(
        slack_emoji_name(&standard("hugs", "\u{1f917}", None)),
        "hugging_face"
    );
    assert_eq!(
        slack_emoji_name(&standard("es", "\u{1f1ea}\u{1f1f8}", None)),
        "flag-es"
    );
    assert_eq!(slack_emoji_name(&standard("+1", "\u{1f44d}", None)), "+1");
    // Already a Slack name (from text): unchanged.
    assert_eq!(
        slack_emoji_name(&emoji_ref("thinking_face")),
        "thinking_face"
    );
    // Custom emoji are sent as they are, even when the name looks like a gemoji one.
    let custom = EmojiRef {
        shortcode: "thinking".into(),
        unicode: None,
        skin_tone: None,
    };
    assert_eq!(slack_emoji_name(&custom), "thinking");
}

#[test]
fn skin_tones_survive_both_ways() {
    let r = reaction_ref("man-shrugging::skin-tone-4");
    assert_eq!(r.skin_tone, Some(3));
    assert_eq!(&*r.shortcode, "man_shrugging");
    assert_eq!(slack_emoji_name(&r), "man-shrugging::skin-tone-4");
    let t = reaction_ref("+1::skin-tone-2");
    assert_eq!(slack_emoji_name(&t), "+1::skin-tone-2");
}

/// Every emoji the picker offers (default tone, with a shortcode) goes out under
/// a Slack name and comes back as the very same reaction, so the own-reaction
/// chip toggles off. Tone variants too.
#[test]
fn every_picker_emoji_round_trips() {
    let mut n = 0;
    let mut unnamed = Vec::new();
    let default_tone =
        |e: &&emojis::Emoji| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default);
    for e in emojis::iter().filter(default_tone) {
        let Some(code) = e.shortcode() else { continue };
        let picked = standard(code, e.as_str(), None);
        let name = slack_emoji_name(&picked);
        if reaction_ref(&name) != picked {
            // Slack has no name for this glyph: it goes out under the shortcode.
            assert_eq!(name, code, "{code} sent as {name}");
            unnamed.push(code);
            continue;
        }
        n += 1;
        for tone in 1u8..=5 {
            let tone_of = match tone {
                1 => emojis::SkinTone::Light,
                2 => emojis::SkinTone::MediumLight,
                3 => emojis::SkinTone::Medium,
                4 => emojis::SkinTone::MediumDark,
                _ => emojis::SkinTone::Dark,
            };
            let Some(t) = e.with_skin_tone(tone_of) else {
                break;
            };
            let toned = standard(code, t.as_str(), Some(tone));
            let name = slack_emoji_name(&toned);
            assert_eq!(
                reaction_ref(&name),
                toned,
                "{code} tone {tone} sent as {name}"
            );
        }
    }
    assert!(n > 1500, "only {n} emoji checked");
    assert!(unnamed.len() < 60, "no Slack name for {unnamed:?}");
}
