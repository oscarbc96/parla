//! Live events that reach a workspace before its first bootstrap answers:
//! notifications, reopened chats and counts.

use std::collections::HashMap;
use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, ts, uid};
use domain::{
    Bootstrap, Broadcast, Conversation, ConversationCounts, ConversationId, ConversationKind,
    ConversationMeta, ConversationPrefs, DndStatus, Effect, Input, Load, Loaded, Mention, Message,
    ProviderError, ProviderEvent, UserGroup, WorkspaceState, reduce,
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

fn group_mention(c: &str, at: &str) -> Message {
    let mut m = msg(c, at, "team");
    m.mentions = Arc::from([Mention::Group("g1".into())]);
    m
}

fn my_group() -> UserGroup {
    UserGroup {
        id: "g1".into(),
        handle: "team".into(),
        name: "Team".into(),
        member_count: 1,
        is_member: true,
        description: "".into(),
    }
}

/// The held messages the effects ask the shell to notify about. The
/// `MaybeNotify` of the post itself is dropped by shells, which do not know
/// the user yet.
fn notified(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::NotifyHeld(m) => Some(m.id.ts.0.to_string()),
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
    post(&mut s, mention("c1", "9.000000"));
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
fn a_post_before_a_closed_cached_row_stays_open_after_an_older_bootstrap() {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    post(&mut s, msg("d1", "9.000000", "hi"));
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![dm(false)],
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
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
    s.caps.close_direct = true;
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

// Mutes, levels and do-not-disturb the provider keeps: known only after the
// bootstrap.

fn here(c: &str, at: &str) -> Message {
    let mut m = msg(c, at, "all");
    m.mentions = Arc::from([Mention::Broadcast(Broadcast::Here)]);
    m
}

/// Painted, for a provider that keeps notification preferences.
fn painted_with_prefs(convs: Vec<Conversation>) -> WorkspaceState {
    let mut s = painted(convs);
    s.caps.notify_prefs = true;
    s
}

fn muted(c: &str) -> HashMap<ConversationId, ConversationPrefs> {
    let prefs = ConversationPrefs {
        muted: true,
        ..Default::default()
    };
    HashMap::from([(cid(c), prefs)])
}

fn prefs(s: &mut WorkspaceState, all: HashMap<ConversationId, ConversationPrefs>) -> Vec<Effect> {
    reduce(s, Input::Loaded(Ok(Loaded::NotifyPrefs(all))))
}

fn failed(s: &mut WorkspaceState, l: Load) -> Vec<Effect> {
    let e = ProviderError::Network("down".into());
    reduce(s, Input::Loaded(Err((l, e))))
}

#[test]
fn a_here_in_a_conversation_the_provider_mutes_neither_notifies_nor_counts() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    post(&mut s, here("c1", "9.000000"));
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert!(notified(&fx).is_empty(), "the mutes are not known yet");
    assert!(notified(&prefs(&mut s, muted("c1"))).is_empty());
    assert_eq!(counts(&s, "c1"), (true, 0));
}

#[test]
fn a_post_in_a_direct_chat_the_provider_mutes_does_not_notify() {
    let mut s = painted_with_prefs(vec![dm(true)]);
    post(&mut s, msg("d1", "9.000000", "hi"));
    assert!(notified(&boot(&mut s, vec![dm(true)])).is_empty());
    assert!(notified(&prefs(&mut s, muted("d1"))).is_empty());
}

#[test]
fn held_posts_notify_once_when_the_preferences_arrive() {
    let mut s = painted_with_prefs(vec![read_to_five("c1"), read_to_five("c2")]);
    post(&mut s, mention("c1", "8.000000"));
    post(&mut s, here("c2", "9.000000"));
    let fx = boot(&mut s, vec![read_to_five("c1"), read_to_five("c2")]);
    assert!(notified(&fx).is_empty(), "the mutes are not known yet");
    // A direct mention gets through a mute, as a live post does.
    assert_eq!(
        notified(&prefs(&mut s, muted("c1"))),
        ["8.000000", "9.000000"]
    );
    assert_eq!(counts(&s, "c2"), (true, 1));
    assert!(notified(&prefs(&mut s, muted("c1"))).is_empty());
}

#[test]
fn a_preferences_event_also_settles_the_held_posts() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    post(&mut s, here("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    let fx = event(&mut s, ProviderEvent::NotifyPrefsChanged(HashMap::new()));
    assert_eq!(notified(&fx), ["9.000000"]);
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
}

#[test]
fn a_provider_keyword_that_arrives_after_the_preferences_notifies_once() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    s.caps.notify_keywords = true;
    post(&mut s, msg("c1", "9.000000", "deploy"));
    boot(&mut s, vec![read_to_five("c1")]);
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
    let keywords = || ProviderEvent::NotifyKeywordsChanged(vec!["deploy".into()]);
    assert_eq!(notified(&event(&mut s, keywords())), ["9.000000"]);
    assert!(notified(&event(&mut s, keywords())).is_empty());
}

#[test]
fn a_failed_keyword_read_does_not_hold_a_direct_mention() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    s.caps.notify_keywords = true;
    post(&mut s, mention("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&failed(&mut s, Load::NotifyPrefs)), ["9.000000"]);
    assert!(
        notified(&event(
            &mut s,
            ProviderEvent::NotifyKeywordsChanged(vec![])
        ))
        .is_empty()
    );
}

#[test]
fn a_user_group_that_arrives_after_the_preferences_notifies_once() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    s.caps.user_groups = true;
    post(&mut s, group_mention("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
    let fx = reduce(&mut s, Input::UserGroupsLoaded(vec![my_group()]));
    assert_eq!(notified(&fx), ["9.000000"]);
    let fx = reduce(&mut s, Input::UserGroupsLoaded(vec![my_group()]));
    assert!(notified(&fx).is_empty());
}

#[test]
fn a_failed_group_read_does_not_hold_a_post_for_ever() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    s.caps.user_groups = true;
    post(&mut s, group_mention("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
    assert_eq!(
        notified(&reduce(&mut s, Input::UserGroupsFailed)),
        ["9.000000"]
    );
    let fx = reduce(&mut s, Input::UserGroupsLoaded(vec![my_group()]));
    assert!(notified(&fx).is_empty());
}

#[test]
fn unknown_preferences_let_only_a_direct_mention_through() {
    let mut s = painted_with_prefs(vec![read_to_five("c1"), dm(true)]);
    post(&mut s, here("c1", "7.000000"));
    post(&mut s, msg("d1", "8.000000", "hi"));
    post(&mut s, mention("c1", "9.000000"));
    assert!(notified(&boot(&mut s, vec![read_to_five("c1"), dm(true)])).is_empty());
    assert_eq!(notified(&failed(&mut s, Load::NotifyPrefs)), ["9.000000"]);
    // Nothing stays held for a later answer.
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
}

#[test]
fn held_posts_wait_for_do_not_disturb_too() {
    let start = || {
        let mut s = painted_with_prefs(vec![read_to_five("c1")]);
        s.caps.dnd = true;
        post(&mut s, mention("c1", "9.000000"));
        assert!(notified(&boot(&mut s, vec![read_to_five("c1")])).is_empty());
        assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
        s
    };
    // The shell's decision reads the status, held by then.
    let mut s = start();
    let paused = DndStatus {
        snooze_until: Some(60),
        ..Default::default()
    };
    let fx = reduce(&mut s, Input::Loaded(Ok(Loaded::Dnd(paused.clone()))));
    assert_eq!(notified(&fx), ["9.000000"]);
    assert_eq!(s.dnd.get(&uid("me")), Some(&paused));
    // Unknown: judged without it, as live posts are.
    let mut s = start();
    assert_eq!(notified(&failed(&mut s, Load::Dnd)), ["9.000000"]);
}

#[test]
fn a_post_read_or_deleted_while_the_preferences_load_does_not_notify() {
    let start = || {
        let mut s = painted_with_prefs(vec![read_to_five("c1")]);
        post(&mut s, mention("c1", "9.000000"));
        boot(&mut s, vec![read_to_five("c1")]);
        s
    };
    let mut s = start();
    marker(&mut s, "c1", "9.000000");
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
    let mut s = start();
    delete(&mut s, "c1", "9.000000");
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
    // Delivered again, it notifies as the live post it is now.
    let mut s = start();
    let fx = post(&mut s, mention("c1", "9.000000"));
    assert!(fx.iter().any(|e| matches!(e, Effect::MaybeNotify { .. })));
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
}

#[test]
fn counts_that_answer_before_the_preferences_stand() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    post(&mut s, here("c1", "9.000000"));
    boot(&mut s, vec![read_to_five("c1")]);
    let provider = ConversationCounts {
        conversation: cid("c1"),
        latest: Some(ts("9.000000")),
        last_read: Some(ts("5.000000")),
        unread: true,
        mentions: 1,
        thread_mentions: 0,
    };
    reduce(&mut s, Input::CountsLoaded(vec![provider]));
    prefs(&mut s, muted("c1"));
    assert_eq!(counts(&s, "c1"), (true, 1));
}

// Threads read elsewhere.

fn reply(at: &str, broadcast: bool) -> Message {
    let mut m = mention("c1", at);
    m.thread_root = Some(ts("4.000000"));
    m.broadcast = broadcast;
    m
}

fn thread_marker(s: &mut WorkspaceState, at: &str) {
    event(
        s,
        ProviderEvent::ThreadReadMarker {
            root: mid("c1", "4.000000"),
            ts: ts(at),
        },
    );
}

#[test]
fn a_reply_read_elsewhere_before_the_bootstrap_does_not_notify() {
    for broadcast in [false, true] {
        let mut s = painted(vec![read_to_five("c1")]);
        post(&mut s, reply("8.000000", broadcast));
        post(&mut s, reply("9.000000", broadcast));
        thread_marker(&mut s, "8.000000");
        let fx = boot(&mut s, vec![read_to_five("c1")]);
        assert_eq!(notified(&fx), ["9.000000"], "broadcast: {broadcast}");
        // The thread was read, not the channel.
        let unread = if broadcast { (true, 2) } else { (false, 0) };
        assert_eq!(counts(&s, "c1"), unread);
    }
}

#[test]
fn a_reply_read_elsewhere_while_the_preferences_load_does_not_notify() {
    let mut s = painted_with_prefs(vec![read_to_five("c1")]);
    post(&mut s, reply("9.000000", false));
    boot(&mut s, vec![read_to_five("c1")]);
    thread_marker(&mut s, "9.000000");
    assert!(notified(&prefs(&mut s, HashMap::new())).is_empty());
}

// A conversation lookup that answers before the bootstrap.

/// Nothing cached, a held mention, and a lookup of its conversation started.
fn looking_up() -> WorkspaceState {
    let mut s = painted(vec![]);
    s.caps.conversation_lookup = true;
    post(&mut s, mention("c1", "9.000000"));
    let fx = event(
        &mut s,
        ProviderEvent::ConversationMetaChanged(ConversationMeta {
            topic: Some("new".into()),
            ..ConversationMeta::new(cid("c1"))
        }),
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Load(Load::Conversation(_))))
    );
    s
}

#[test]
fn a_lookup_that_answers_before_the_bootstrap_keeps_the_held_post() {
    // An answer that says nothing of the post, and one that counts it.
    let mut counted = read_to_five("c1");
    counted.latest = Some(ts("9.000000"));
    counted.unread = true;
    counted.mentions = 1;
    for row in [read_to_five("c1"), counted] {
        let mut s = looking_up();
        reduce(&mut s, Input::Loaded(Ok(Loaded::Conversation(row))));
        let fx = boot(&mut s, vec![read_to_five("c1")]);
        assert_eq!(notified(&fx), ["9.000000"]);
        assert_eq!(counts(&s, "c1"), (true, 1));
    }
}

#[test]
fn a_lookup_that_fails_before_the_bootstrap_keeps_the_held_post() {
    let mut s = looking_up();
    failed(&mut s, Load::Conversation(cid("c1")));
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    assert_eq!(notified(&fx), ["9.000000"]);
    assert_eq!(counts(&s, "c1"), (true, 1));
}

#[test]
fn a_chat_looked_up_as_closed_stays_reopened_by_its_post() {
    let mut s = painted(vec![]);
    s.caps.conversation_lookup = true;
    post(&mut s, msg("d1", "9.000000", "hi"));
    event(
        &mut s,
        ProviderEvent::ConversationMetaChanged(ConversationMeta::new(cid("d1"))),
    );
    reduce(&mut s, Input::Loaded(Ok(Loaded::Conversation(dm(false)))));
    boot(&mut s, vec![dm(false)]);
    assert!(s.conversations[&cid("d1")].is_open);
}

// A close the answer may not know of.

fn covering(open: bool) -> Conversation {
    let mut row = dm(open);
    row.latest = Some(ts("9.000000"));
    row.unread = true;
    row.mentions = 1;
    row
}

fn meta_open(s: &mut WorkspaceState, open: bool) {
    event(
        s,
        ProviderEvent::ConversationMetaChanged(ConversationMeta {
            is_open: Some(open),
            ..ConversationMeta::new(cid("d1"))
        }),
    );
}

#[test]
fn a_chat_closed_after_the_answer_was_built_stays_closed() {
    // Closed here.
    let mut s = painted(vec![dm(false)]);
    s.caps.close_direct = true;
    post(&mut s, msg("d1", "9.000000", "hi"));
    reduce(&mut s, Input::CloseConversation(cid("d1")));
    boot(&mut s, vec![covering(true)]);
    assert!(!s.conversations[&cid("d1")].is_open);
    // Closed elsewhere, cached or not.
    for cached in [vec![dm(false)], vec![]] {
        let mut s = painted(cached);
        post(&mut s, msg("d1", "9.000000", "hi"));
        meta_open(&mut s, false);
        boot(&mut s, vec![covering(true)]);
        assert!(!s.conversations[&cid("d1")].is_open);
    }
}

#[test]
fn a_chat_reopened_after_its_close_stays_open() {
    // By a newer post, by the user elsewhere, or by a message only the answer
    // knows of.
    for cached in [vec![dm(false)], vec![]] {
        let start = || {
            let mut s = painted(cached.clone());
            post(&mut s, msg("d1", "8.000000", "hi"));
            meta_open(&mut s, false);
            s
        };
        let mut s = start();
        post(&mut s, msg("d1", "9.000000", "again"));
        boot(&mut s, vec![dm(false)]);
        assert!(s.conversations[&cid("d1")].is_open);
        let mut s = start();
        meta_open(&mut s, true);
        boot(&mut s, vec![dm(true)]);
        assert!(s.conversations[&cid("d1")].is_open);
        let mut s = start();
        boot(&mut s, vec![covering(true)]);
        assert!(s.conversations[&cid("d1")].is_open);
    }
}

#[test]
fn an_edit_before_the_bootstrap_shows_in_the_notification() {
    let mut s = painted(vec![read_to_five("c1")]);
    post(&mut s, mention("c1", "9.000000"));
    event(
        &mut s,
        ProviderEvent::MessageEdited {
            id: mid("c1", "9.000000"),
            text: "new".into(),
            plain: "new".into(),
            edited: ts("9.500000"),
        },
    );
    let fx = boot(&mut s, vec![read_to_five("c1")]);
    let text = fx.iter().find_map(|e| match e {
        Effect::NotifyHeld(m) => Some(m.plain.to_string()),
        _ => None,
    });
    assert_eq!(text.as_deref(), Some("new"));
}
