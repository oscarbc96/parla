use domain::{ComposedText, ConversationKind, can_send, draft_write, placeholder_conversation};

fn body(t: &str) -> ComposedText {
    ComposedText::plain(t)
}

#[test]
fn blank_text_cannot_be_sent() {
    assert!(!can_send(""));
    assert!(!can_send("  \n\t "));
    assert!(can_send(" hi "));
}

#[test]
fn a_blank_body_deletes_the_draft() {
    let old = body("hello");
    let w = draft_write(Some((&old, 10)), body("   "), 20);
    assert_eq!(w.body, None);
    assert!(w.changed, "deleting a saved draft is a change");
    let w = draft_write(None, body(""), 20);
    assert_eq!(w.body, None);
    assert!(!w.changed, "nothing saved, nothing deleted");
}

#[test]
fn an_unchanged_body_keeps_its_edit_time() {
    let old = body("hello");
    let w = draft_write(Some((&old, 10)), body("hello"), 20);
    assert_eq!(w.body, Some(body("hello")));
    assert_eq!(w.edited, 10);
    assert!(!w.changed);
}

#[test]
fn a_new_or_edited_body_takes_the_current_time() {
    let w = draft_write(None, body("hi"), 20);
    assert_eq!((w.edited, w.changed), (20, true));
    let old = body("hi");
    let w = draft_write(Some((&old, 10)), body("hi there"), 30);
    assert_eq!((w.edited, w.changed), (30, true));
}

#[test]
fn the_placeholder_names_channels_with_a_hash() {
    assert_eq!(
        placeholder_conversation(ConversationKind::Channel, "design"),
        Some("#design".into())
    );
    assert_eq!(
        placeholder_conversation(ConversationKind::PrivateChannel, "ops"),
        Some("#ops".into())
    );
    assert_eq!(
        placeholder_conversation(ConversationKind::Direct, "Ann"),
        Some("Ann".into())
    );
    assert_eq!(placeholder_conversation(ConversationKind::Direct, ""), None);
}
