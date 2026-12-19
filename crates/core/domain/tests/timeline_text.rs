//! The words and names of a timeline row, thread summary and reaction pill,
//! from the core catalog (shared by the desktop and the phone apps).

use std::sync::Arc;

use domain::reactions::{
    MAX_TOOLTIP_NAMES, glyph, pill_label, pills_of, tooltip_for, tooltip_text,
};
use domain::test_support::{member, msg, uid};
use domain::threads::{MAX_SUMMARY_AUTHORS, has_summary, summary_author_names, summary_for};
use domain::timeline::{
    DayLabel, IntroAction, RowKey, author_name, channel_intro_detail, channel_intro_heading,
    day_text, direct_intro_line, edited_text, empty_text, group_intro_count, group_intro_line,
    intro_text, loading_text, new_divider_text, offline_queued_text, replies_text, row_key,
    row_name, self_intro_line, user_name,
};
use domain::{EmojiRef, MessageTs, Reaction};
use i18n::Localizer;
use jiff::tz::TimeZone;

const NOW: i64 = 1_700_000_000;

fn loc(code: &str) -> Localizer {
    Localizer::new(vec![code.parse().unwrap(), "en".parse().unwrap()], &[]).unwrap()
}

#[test]
fn day_text_is_localised() {
    let tz = TimeZone::UTC;
    assert_eq!(day_text(DayLabel::Today, &tz, &loc("en")), "Today");
    assert_eq!(day_text(DayLabel::Yesterday, &tz, &loc("en")), "Yesterday");
    assert_eq!(day_text(DayLabel::Yesterday, &tz, &loc("es")), "Ayer");
    assert_eq!(day_text(DayLabel::On(NOW), &tz, &loc("en")), "Nov 14, 2023");
}

#[test]
fn row_key_follows_the_client_id_then_the_message_id() {
    let plain = msg("C1", "1000.000001", "a");
    assert_eq!(row_key(&plain), RowKey::Id(plain.id.clone()));
    let mut sent = plain.clone();
    sent.client_msg_id = Some(domain::test_support::cmid("c1"));
    let key = row_key(&sent);
    assert!(matches!(key, RowKey::Client(_)));
    let mut confirmed = msg("C1", "1000.000009", "a");
    confirmed.client_msg_id = sent.client_msg_id.clone();
    assert_eq!(row_key(&confirmed), key);
}

#[test]
fn unresolved_ids_show_a_placeholder_never_the_raw_id() {
    let l = loc("en");
    assert_eq!(&*author_name(None, &l), "Unknown");
    assert_eq!(user_name(None, &l), "Unknown");
    let known = member("U0ABC123", "Ana Reyes");
    assert_eq!(&*author_name(Some(&known), &l), "Ana Reyes");
    assert_eq!(user_name(Some(&known), &l), "Ana Reyes");
}

#[test]
fn handle_only_member_shows_the_handle() {
    let l = loc("en");
    let mut h = member("U0ABC123", "");
    h.display_name = "".into();
    h.real_name = "".into();
    h.handle = "ana".into();
    assert_eq!(&*author_name(Some(&h), &l), "ana");
    assert_eq!(user_name(Some(&h), &l), "ana");
}

#[test]
fn a_notice_row_is_named_by_its_text() {
    let mut notice = msg("C1", "1010.000001", "x");
    notice.author = None;
    notice.notice = true;
    notice.plain = "Ana started a call".into();
    assert_eq!(
        &*row_name(&notice, &Arc::<str>::from("Ana")),
        "Ana started a call"
    );
    assert_eq!(
        &*row_name(&msg("C1", "1000.000001", "x"), &Arc::<str>::from("Ana")),
        "Ana"
    );
}

#[test]
fn the_timeline_words_come_from_the_core_catalog() {
    let (en, es) = (loc("en"), loc("es"));
    assert_eq!(new_divider_text(&en), "New");
    assert_eq!(new_divider_text(&loc("ca")), "Nou");
    assert_eq!(edited_text(&en), "(edited)");
    assert_eq!(empty_text(&en), "No messages yet");
    assert_eq!(
        loading_text(&en),
        "Loading history from cache, then the server"
    );
    assert!(channel_intro_heading("#brand", &en).contains("#brand"));
    assert_eq!(
        channel_intro_detail(&en),
        "Here are a few ways to get going."
    );
    assert!(direct_intro_line("Ana", &en).contains("Ana"));
    assert!(group_intro_line("Ana, Bo", &es).contains("Ana, Bo"));
    assert!(self_intro_line(&en).starts_with("This is your space"));
    assert!(group_intro_count(1, &en).contains("1 person and you"));
    assert!(group_intro_count(3, &en).contains("3 people and you"));
    assert_eq!(IntroAction::AddPeople.label(&en), "Add people");
    assert_eq!(IntroAction::SetTopic.label(&en), "Set a topic");
    assert_eq!(IntroAction::Profile.label(&en), "View profile");
    assert_eq!(IntroAction::Share.label(&en), "Share a file");
}

#[test]
fn replies_and_the_offline_line_count() {
    let l = loc("en");
    assert_eq!(replies_text(1, &l), "1 reply");
    assert_eq!(replies_text(4, &l), "4 replies");
    assert!(offline_queued_text(0, &l).starts_with("You are offline. Messages"));
    assert!(offline_queued_text(1, &l).contains("1 message will send"));
    assert!(offline_queued_text(5, &l).contains("5 messages will send"));
}

fn root() -> domain::Message {
    let mut m = msg("C1", "1000.000001", "root");
    m.reply_count = 2;
    m.latest_reply = Some(MessageTs(Arc::from("1060.000001")));
    m.reply_users = Arc::from(vec![uid("u1"), uid("u2"), uid("u3"), uid("u4")]);
    m
}

#[test]
fn a_thread_root_with_replies_has_a_summary() {
    let l = loc("en");
    let m = root();
    assert!(has_summary(&m));
    let s = summary_for(&m, 1090, &l).expect("summary");
    assert_eq!(s.label, "2 replies");
    assert_eq!(s.latest, "just now");
    let mut reply = root();
    reply.thread_root = Some(MessageTs(Arc::from("900.000001")));
    assert!(!has_summary(&reply));
    assert!(summary_for(&reply, 1090, &l).is_none());
    let mut quiet = root();
    quiet.reply_count = 0;
    assert!(summary_for(&quiet, 1090, &l).is_none());
}

#[test]
fn summary_authors_are_capped_and_never_raw_ids() {
    let l = loc("en");
    let bob = member("u2", "Bob");
    let names = summary_author_names(&root(), |u| (u == &uid("u2")).then_some(&bob), &l);
    assert_eq!(names.len(), MAX_SUMMARY_AUTHORS);
    assert_eq!(
        names.iter().map(|n| &**n).collect::<Vec<_>>(),
        ["Unknown", "Bob", "Unknown"]
    );
}

fn thumbs() -> EmojiRef {
    EmojiRef {
        shortcode: "thumbsup".into(),
        unicode: Some("\u{1F44D}".into()),
        skin_tone: None,
    }
}

fn custom() -> EmojiRef {
    EmojiRef {
        shortcode: "party".into(),
        unicode: None,
        skin_tone: None,
    }
}

#[test]
fn glyphs_and_labels() {
    assert_eq!(glyph(&thumbs()), "\u{1F44D}");
    assert_eq!(glyph(&custom()), ":party:");
    let r = Reaction {
        emoji: thumbs(),
        count: 2,
        users: Arc::from(vec![uid("u1"), uid("u2")]),
        me: false,
    };
    assert_eq!(pill_label(&r), "\u{1F44D} 2");
}

#[test]
fn pills_keep_the_users_and_the_tooltip_names_them() {
    let mut m = msg("C1", "1000.000001", "hi");
    m.reactions = Arc::from(vec![Reaction {
        emoji: thumbs(),
        count: 2,
        users: Arc::from(vec![uid("u1"), uid("u2")]),
        me: false,
    }]);
    let pills = pills_of(&m, |_| None);
    assert_eq!(pills.len(), 1);
    assert_eq!(pills[0].users.len(), 2);
    let bob = member("u2", "Bob");
    let text = tooltip_for(
        &pills[0].users,
        |u| (u == &uid("u2")).then_some(&bob),
        &loc("en"),
    );
    assert_eq!(text, "Unknown, Bob");
}

#[test]
fn a_long_tooltip_collapses_into_and_others() {
    let names: Vec<String> = (0..MAX_TOOLTIP_NAMES + 3)
        .map(|i| format!("user{i}"))
        .collect();
    let t = tooltip_text(&names, &loc("en"));
    assert!(t.starts_with("user0, user1"), "{t}");
    assert!(t.ends_with("3 others"), "{t}");
    assert_eq!(tooltip_text(&names[..2], &loc("en")), "user0, user1");
}

fn intro_state() -> domain::WorkspaceState {
    let mut st = domain::WorkspaceState::new(settings::WorkspaceKey::new("fake", "w1"), 10);
    st.self_user = Some(uid("u1"));
    st.members.insert(uid("u1"), member("u1", "Me"));
    st.members.insert(uid("u2"), member("u2", "Bob"));
    st
}

#[test]
fn a_channel_intro_names_the_channel_and_hints() {
    let l = loc("en");
    let st = intro_state();
    let mut c = domain::test_support::conv("C1", "general");
    c.kind = domain::ConversationKind::Channel;
    let i = intro_text(Some(&st), &c, &l);
    assert_eq!(i.title, "This is the start of #general");
    assert_eq!(i.line, "Here are a few ways to get going.");
    c.kind = domain::ConversationKind::PrivateChannel;
    assert_eq!(intro_text(Some(&st), &c, &l), i);
}

#[test]
fn a_direct_intro_names_the_peer() {
    let l = loc("en");
    let st = intro_state();
    let mut c = domain::test_support::conv("D1", "bob");
    c.kind = domain::ConversationKind::Direct;
    c.peer = Some(uid("u2"));
    let i = intro_text(Some(&st), &c, &l);
    assert_eq!(i.title, "Bob");
    assert_eq!(
        i.line,
        "This is the start of your conversation with Bob. Messages here are only between the two of you."
    );
    // No workspace state: the conversation's own name.
    let i = intro_text(None, &c, &l);
    assert_eq!(i.title, "bob");
}

#[test]
fn a_group_intro_lists_the_others() {
    let l = loc("en");
    let st = intro_state();
    let mut c = domain::test_support::conv("G1", "mpdm-bob--carla-1");
    c.kind = domain::ConversationKind::Group;
    c.participants = Arc::from([Arc::<str>::from("bob"), Arc::from("carla")]);
    let i = intro_text(Some(&st), &c, &l);
    assert!(!i.title.is_empty());
    assert_eq!(
        i.line,
        format!("This is the start of your conversation with {}.", i.title)
    );
}

#[test]
fn a_self_intro_has_its_own_line() {
    let l = loc("en");
    let st = intro_state();
    let mut c = domain::test_support::conv("D9", "me");
    c.kind = domain::ConversationKind::Direct;
    c.peer = Some(uid("u1"));
    let i = intro_text(Some(&st), &c, &l);
    assert_eq!(i.line, self_intro_line(&l));
    assert!(i.line.starts_with("This is your space"));
}
