//! `cache::load`: what a host paints before the provider answers.

use domain::PersistOp;
use domain::test_support::{cid, conv, member, msg};
use effects::cache;
use futures::executor::block_on;
use settings::WorkspaceKey;
use store::{MemoryStore, Store};

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w")
}

#[test]
fn an_empty_store_loads_nothing() {
    let st = MemoryStore::default();
    let c = block_on(cache::load(&st, &ws(), 50, true));
    assert!(c.conversations.is_empty() && c.members.is_empty());
    assert!(c.conversation.is_none() && c.messages.is_empty());
    assert!(c.latest.is_empty());
}

#[test]
fn the_most_recently_active_conversation_is_loaded_oldest_first() {
    let st = MemoryStore::default();
    let w = ws();
    block_on(async {
        st.apply(
            &w,
            PersistOp::Conversations(vec![conv("c1", "a"), conv("c2", "b")]),
        )
        .await
        .unwrap();
        st.apply(&w, PersistOp::Members(vec![member("u1", "Ana")]))
            .await
            .unwrap();
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: vec![msg("c1", "1.000001", "old")],
            },
        )
        .await
        .unwrap();
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c2"),
                messages: vec![msg("c2", "2.000001", "one"), msg("c2", "3.000001", "two")],
            },
        )
        .await
        .unwrap();
    });
    let c = block_on(cache::load(&st, &w, 50, true));
    assert_eq!(c.conversations.len(), 2);
    assert_eq!(c.members.len(), 1);
    assert_eq!(c.conversation, Some(cid("c2")));
    let texts: Vec<_> = c.messages.iter().map(|m| m.text.to_string()).collect();
    assert_eq!(texts, ["one", "two"]);
    assert_eq!(c.latest.len(), 2);
}

#[test]
fn the_window_bounds_the_messages() {
    let st = MemoryStore::default();
    let w = ws();
    block_on(async {
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: (1..=5)
                    .map(|i| msg("c1", &format!("{i}.000001"), "m"))
                    .collect(),
            },
        )
        .await
        .unwrap();
    });
    let c = block_on(cache::load(&st, &w, 2, true));
    assert_eq!(c.messages.len(), 2);
    assert_eq!(&*c.messages[1].id.ts.0, "5.000001");
}

#[test]
fn drafts_are_read_only_when_asked() {
    let st = MemoryStore::default();
    let w = ws();
    let key = domain::DraftKey {
        conversation: cid("c1"),
        thread: None,
    };
    block_on(st.draft_put(&w, key, Some(domain::ComposedText::plain("hi")), 1)).unwrap();
    assert!(block_on(cache::load(&st, &w, 5, false)).drafts.is_none());
    assert_eq!(
        block_on(cache::load(&st, &w, 5, true))
            .drafts
            .unwrap()
            .len(),
        1
    );
}
