//! Live events that reach a workspace before its first bootstrap answers:
//! notifications, reopened chats and counts.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{
    Bootstrap, Conversation, ConversationKind, ConversationMeta, Effect, Input, Mention, Message,
    ProviderEvent, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

/// Starting: the cache is painted and no bootstrap has answered.
fn painted(convs: Vec<Conversation>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: convs,
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
    s
}

fn boot(s: &mut WorkspaceState, convs: Vec<Conversation>) -> Vec<Effect> {
    reduce(
        s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: convs,
            members: vec![],
        }),
    )
}

fn event(s: &mut WorkspaceState, e: ProviderEvent) -> Vec<Effect> {
    reduce(s, Input::Provider(e))
}

fn post(s: &mut WorkspaceState, m: Message) -> Vec<Effect> {
    event(s, ProviderEvent::MessagePosted(m))
}

fn marker(s: &mut WorkspaceState, c: &str, at: &str) {
    event(
        s,
        ProviderEvent::ReadMarker {
            conversation: cid(c),
            ts: ts(at),
        },
    );
}

fn delete(s: &mut WorkspaceState, c: &str, at: &str) {
    event(s, ProviderEvent::MessageDeleted(mid(c, at)));
}

/// Channel `id`, read up to 5, with nothing newer.
fn read_to_five(id: &str) -> Conversation {
    let mut c = conv(id, "general");
    c.last_read = Some(ts("5.000000"));
    c.latest = Some(ts("5.000000"));
    c
}

fn dm(open: bool) -> Conversation {
    let mut c = read_to_five("d1");
    c.kind = ConversationKind::Direct;
    c.is_open = open;
    c
}

fn mention(c: &str, at: &str) -> Message {
    let mut m = msg(c, at, "yo");
    m.mentions = Arc::from([Mention::User(uid("me"))]);
    m
}

/// The messages the effects ask the shell to notify about.
fn notified(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::NotifyHeld(m) => Some(m.id.ts.0.to_string()),
            Effect::MaybeNotify { message, .. } => Some(message.ts.0.to_string()),
            _ => None,
        })
        .collect()
}

fn counts(s: &WorkspaceState, c: &str) -> (bool, u32) {
    let c = &s.conversations[&cid(c)];
    (c.unread, c.mentions)
}

// Gap 1: notifications.

#[test]
fn a_post_before_the_first_bootstrap_notifies_once_when_it_answers() {
    let mut s = painted(vec![read_to_five("c1")]);
    let before = post(&mut s, mention("c1", "9.000000"));
    assert!(notified(&before).is_empty());
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&fx), ["9.000000"]);
    // Neither a second bootstrap nor the same post again brings it back.
    assert!(notified(&boot(&mut s, vec![read_to_five("c1")])).is_empty());
}

#[test]
fn a_post_the_bootstrap_already_counts_notifies_once() {
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    let mut row = read_to_five("c1");
    row.latest = Some(ts("9.000000"));
    row.unread = true;
    row.mentions = 1;
    assert_eq!(notified(&boot(&mut s, vec![row])), ["9.000000"]);
}

#[test]
fn a_post_delivered_twice_before_the_first_bootstrap_notifies_once() {
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    post(&mut s, mention("c1", "9.000000"));
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&fx), ["9.000000"]);
    assert_eq!(counts(&s, "c1"), (true, 1));
}

#[test]
fn a_thread_reply_before_the_first_bootstrap_notifies_and_is_not_counted() {
    let mut s = painted(vec![read_to_five("c1")]);
    let mut reply = mention("c1", "9.000000");
    reply.thread_root = Some(ts("4.000000"));
    post(&mut s, reply);
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&fx), ["9.000000"]);
    assert_eq!(counts(&s, "c1"), (false, 0));
}

#[test]
fn a_post_in_an_uncached_listed_conversation_notifies_once() {
    let mut s = painted(vec![]);
    post(&mut s, mention("c1", "9.000000"));
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&fx), ["9.000000"]);
}

#[test]
fn an_own_post_before_the_first_bootstrap_does_not_notify() {
    let mut s = painted(vec![read_to_five("c1")]);
    let mut m = mention("c1", "9.000000");
    m.author = Some(uid("me"));
    post(&mut s, m);
    assert!(notified(&boot(&mut s, vec![read_to_five("c1")])).is_empty());
}

#[test]
fn a_muted_conversation_does_not_notify_without_a_direct_mention() {
    let mut muted = read_to_five("c1");
    muted.is_muted = true;
    let mut s = painted(vec![muted.clone()]);
    post(&mut s, msg("c1", "9.000000", "noise"));
    assert!(notified(&boot(&mut s, vec![muted])).is_empty());
}

#[test]
fn a_post_read_elsewhere_does_not_notify() {
    // By a marker event before the bootstrap.
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    marker(&mut s, "c1", "9.000000");
    assert!(notified(&boot(&mut s, vec![read_to_five("c1")])).is_empty());
    // By the bootstrap's own marker.
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    let mut row = read_to_five("c1");
    row.last_read = Some(ts("9.000000"));
    row.latest = Some(ts("9.000000"));
    assert!(notified(&boot(&mut s, vec![row])).is_empty());
    // In a conversation the cache did not hold.
    let mut s = painted(vec![]);
    post(&mut s, mention("c1", "9.000000"));
    marker(&mut s, "c1", "9.000000");
    assert!(notified(&boot(&mut s, vec![read_to_five("c1")])).is_empty());
}

// Gap 2: a reopened chat.

#[test]
fn a_chat_reopened_by_a_post_stays_open_after_an_older_bootstrap() {
    let mut s = painted(vec![dm(false)]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    boot(&mut s, vec![dm(false)]);
    assert!(s.conversations[&cid("d1")].is_open);
}

#[test]
fn an_uncached_chat_with_a_post_stays_open_after_an_older_bootstrap() {
    let mut s = painted(vec![]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    boot(&mut s, vec![dm(false)]);
    assert!(s.conversations[&cid("d1")].is_open);
    assert_eq!(s.conversations[&cid("d1")].latest, Some(ts("9.000000")));
}

#[test]
fn a_chat_closed_after_the_post_stays_closed() {
    // Closed here, before an answer that still shows it open.
    let mut s = painted(vec![dm(false)]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    reduce(&mut s, Input::CloseConversation(cid("d1")));
    boot(&mut s, vec![dm(true)]);
    assert!(!s.conversations[&cid("d1")].is_open);
    // Closed elsewhere.
    let mut s = painted(vec![dm(false)]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    event(
        &mut s,
        ProviderEvent::ConversationMetaChanged(ConversationMeta {
            is_open: Some(false),
            ..ConversationMeta::new(cid("d1"))
        }),
    );
    boot(&mut s, vec![dm(false)]);
    assert!(!s.conversations[&cid("d1")].is_open);
    // An answer newer than the post says it is closed.
    let mut s = painted(vec![dm(false)]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    let mut row = dm(false);
    row.latest = Some(ts("9.000000"));
    boot(&mut s, vec![row]);
    assert!(!s.conversations[&cid("d1")].is_open);
}

// Gap 3: counts from the bootstrap alone.

#[test]
fn a_post_deleted_before_the_first_bootstrap_is_not_counted() {
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    delete(&mut s, "c1", "9.000000");
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(counts(&s, "c1"), (false, 0));
    assert_eq!(s.conversations[&cid("c1")].latest, Some(ts("5.000000")));
    assert!(notified(&fx).is_empty());
}

#[test]
fn a_cached_mention_deleted_before_the_first_bootstrap_is_not_counted() {
    let mut cached = read_to_five("c1");
    cached.latest = Some(ts("9.000000"));
    cached.unread = true;
    cached.mentions = 1;
    let mut s = painted(vec![cached]);
    delete(&mut s, "c1", "9.000000");
    boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(counts(&s, "c1"), (false, 0));
}

#[test]
fn deleting_one_of_two_early_posts_leaves_the_other_counted() {
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "8.000000"));
    post(&mut s, mention("c1", "9.000000"));
    delete(&mut s, "c1", "9.000000");
    boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(counts(&s, "c1"), (true, 1));
    assert_eq!(s.conversations[&cid("c1")].latest, Some(ts("8.000000")));
}

#[test]
fn a_post_in_an_uncached_conversation_is_counted_by_the_bootstrap() {
    let mut s = painted(vec![]);
    post(&mut s, mention("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(counts(&s, "c1"), (true, 1));
    assert_eq!(s.conversations[&cid("c1")].latest, Some(ts("9.000000")));
}
