//! The demo workspace used for product screenshots.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use domain::test_support::demo::{
    CALL_SHARER, CONVERSATION, NAME, SEARCH, demo_workspace, live_call, thread_root,
};
use domain::test_support::{FakeFactory, FakeProvider, cid, cmid, conv, msg, uid};
use domain::{
    Capabilities, ChatProvider, ConversationKind, Message, MessageTs, ProviderFactory, SearchQuery,
    SearchSort,
};
use futures::executor::block_on;

const NOW: u64 = 1_750_000_000;

#[test]
fn has_named_channels_people_and_unread_badges() {
    let b = block_on(demo_workspace(NOW).bootstrap()).unwrap();
    let of = |k| b.conversations.iter().filter(move |c| c.kind == k);
    assert!(of(ConversationKind::Channel).count() >= 10);
    assert!(of(ConversationKind::Direct).count() >= 4);
    assert!(b.conversations.iter().any(|c| c.mentions > 0));
    assert!(b.conversations.iter().any(|c| c.unread && c.mentions == 0));
    let names: HashSet<_> = b.conversations.iter().map(|c| c.name.clone()).collect();
    assert_eq!(names.len(), b.conversations.len(), "names repeat");
    let people: HashSet<_> = b.members.iter().map(|m| m.id.clone()).collect();
    for c in of(ConversationKind::Direct) {
        assert!(people.contains(c.peer.as_ref().unwrap()), "{}", c.name);
    }
}

#[test]
fn open_conversation_shows_reactions_code_and_a_thread() {
    let p = demo_workspace(NOW);
    let people: HashSet<_> = block_on(p.bootstrap())
        .unwrap()
        .members
        .into_iter()
        .map(|m| m.id)
        .collect();
    let page = block_on(p.history(&cid(CONVERSATION), None, 100)).unwrap();
    assert!(page.messages.iter().any(|m| !m.reactions.is_empty()));
    assert!(page.messages.iter().any(|m| m.text.contains("```")));
    for m in &page.messages {
        assert!(people.contains(m.author.as_ref().unwrap()));
        let secs: u64 = m.id.ts.0.split('.').next().unwrap().parse().unwrap();
        assert!(secs <= NOW, "a message from the future");
    }
    assert!(
        page.messages.iter().all(|m| m.thread_root.is_none()),
        "a thread reply shows in the channel"
    );
    let root = thread_root(NOW);
    let root = page.messages.iter().find(|m| m.id == root).unwrap();
    let replies = block_on(p.replies(&cid(CONVERSATION), &root.id.ts, None, 100)).unwrap();
    let count = replies
        .messages
        .iter()
        .filter(|m| m.thread_root.as_ref() == Some(&root.id.ts) && m.id != root.id)
        .count();
    assert!(count >= 3);
    assert_eq!(root.reply_count as usize, count);
}

#[test]
fn the_factory_shows_the_company_name() {
    assert_eq!(FakeFactory::default().display_name(), "Fake");
    let f = FakeFactory::default().with_display_name(NAME);
    assert_eq!(f.display_name(), "Tidewick");
}

#[test]
fn every_conversation_has_messages_and_search_finds_some() {
    let p = demo_workspace(NOW);
    for c in block_on(p.bootstrap()).unwrap().conversations {
        let page = block_on(p.history(&c.id, None, 5)).unwrap();
        assert_eq!(
            page.messages.last().map(|m| m.id.ts.clone()),
            c.latest,
            "{}",
            c.name
        );
    }
    let q = domain::SearchQuery::default();
    let hits = block_on(p.search_messages(&q, None, 20)).unwrap();
    assert!(hits.items.len() >= 3);
    for h in hits.items {
        assert!(h.message.text.to_lowercase().contains(SEARCH));
    }
}

#[test]
fn a_call_with_a_shared_screen_can_run_in_the_open_conversation() {
    let p = demo_workspace(NOW);
    let caps = p.capabilities();
    assert!(caps.live_calls && caps.call_surface && caps.native_calls);
    let call = live_call(NOW);
    assert_eq!(call.conversation, cid(CONVERSATION));
    assert!(call.started < NOW as i64);
    assert!(call.participants.len() >= 3);
    let b = block_on(p.bootstrap()).unwrap();
    for user in call.participants.iter() {
        assert!(b.members.iter().any(|m| m.id == *user), "{user:?}");
    }
    assert!(call.participants.iter().any(|u| *u.0 == *CALL_SHARER));
}

/// What `send` answers on a demo stamped with the real clock, as the demo page
/// has it. It runs on its own thread, so a send that never ends fails the test.
fn sent_now(send: impl FnOnce(&FakeProvider, u64) -> Message + Send + 'static) -> Message {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(send(&demo_workspace(now), now));
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("the send answers at once")
}

fn newest(p: &FakeProvider) -> MessageTs {
    let page = block_on(p.history(&cid(CONVERSATION), None, 100)).unwrap();
    page.messages.last().unwrap().id.ts.clone()
}

#[test]
fn a_message_sent_now_is_the_newest_of_the_conversation() {
    let m = sent_now(|p, _| {
        let before = newest(p);
        let send = |text, key| block_on(p.send(&cid(CONVERSATION), text, None, cmid(key))).unwrap();
        let first = send("On it", "k1");
        assert!(first.id.ts > before);
        let second = send("Done", "k2");
        assert!(second.id.ts > first.id.ts);
        assert_eq!(newest(p), second.id.ts);
        second
    });
    assert_eq!(&*m.text, "Done");
}

#[test]
fn a_reply_sent_now_joins_its_thread() {
    let m = sent_now(|p, now| {
        let root = thread_root(now).ts;
        let sent =
            block_on(p.send(&cid(CONVERSATION), "Agreed", Some(root.clone()), cmid("k1"))).unwrap();
        let page = block_on(p.replies(&cid(CONVERSATION), &root, None, 100)).unwrap();
        assert_eq!(page.messages.last().unwrap().id, sent.id);
        assert_eq!(sent.thread_root, Some(root));
        sent
    });
    assert_eq!(&*m.text, "Agreed");
}

#[test]
fn a_text_search_reads_the_messages_held() {
    let p = FakeProvider::new("T1", uid("u1"))
        .with_capabilities(Capabilities {
            search: true,
            ..Capabilities::default()
        })
        .with_text_search(|t| t.replace('*', ""));
    p.add_conversation(conv("c1", "one"));
    p.add_conversation(conv("c2", "two"));
    p.add_message(msg("c1", "1.0", "A *Café* by the sea"));
    p.add_message(msg("c2", "2.0", "The sea is calm"));
    let find = |q: SearchQuery| -> Vec<String> {
        let page = block_on(p.search_messages(&q, None, 20)).unwrap();
        page.items.iter().map(|h| h.snippet.to_string()).collect()
    };
    let text = |t: &str| SearchQuery {
        text: Arc::from(t),
        ..Default::default()
    };
    assert_eq!(find(text("SEA")), ["The sea is calm", "A Café by the sea"]);
    assert_eq!(find(text("cafe sea")), ["A Café by the sea"]);
    assert_eq!(find(text("sea -calm")), ["A Café by the sea"]);
    assert_eq!(find(text("\"is calm\"")), ["The sea is calm"]);
    assert!(find(text("zebra")).is_empty());
    let mut one = text("sea");
    one.conversations = vec![cid("c1")];
    assert_eq!(find(one), ["A Café by the sea"]);
    let mut old = text("sea");
    old.sort = SearchSort::Oldest;
    assert_eq!(find(old), ["A Café by the sea", "The sea is calm"]);
}
