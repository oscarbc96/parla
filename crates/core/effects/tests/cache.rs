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

#[test]
fn newest_reads_one_bounded_window_oldest_first() {
    let st = MemoryStore::default();
    let w = ws();
    block_on(
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: (1..=5)
                    .map(|i| msg("c1", &format!("{i}.000001"), &format!("m{i}")))
                    .collect(),
            },
        ),
    )
    .unwrap();
    let got = block_on(cache::newest(&st, &w, &cid("c1"), 3));
    let texts: Vec<_> = got.iter().map(|m| m.text.to_string()).collect();
    assert_eq!(texts, ["m3", "m4", "m5"]);
}

#[test]
fn the_newest_page_stops_at_a_recorded_gap() {
    let st = MemoryStore::default();
    let w = ws();
    let rows = |a: u32, b: u32| -> Vec<_> {
        (a..=b)
            .map(|i| msg("c1", &format!("{i}.000001"), &format!("m{i}")))
            .collect()
    };
    block_on(async {
        st.apply(&w, PersistOp::Conversations(vec![conv("c1", "a")]))
            .await
            .unwrap();
        let mut all = rows(60, 100);
        all.extend(rows(390, 400));
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: all,
            },
        )
        .await
        .unwrap();
        st.apply(
            &w,
            PersistOp::AddGap(domain::Gap {
                conversation: cid("c1"),
                after: domain::test_support::ts("100.000001"),
                before: domain::test_support::ts("390.000001"),
            }),
        )
        .await
        .unwrap();
    });
    let shown = block_on(cache::newest(&st, &w, &cid("c1"), 50));
    assert_eq!(
        shown.first().map(|m| &*m.text),
        Some("m390"),
        "only the rows above the hole are painted"
    );
    assert_eq!(shown.len(), 11);
}

#[test]
fn the_painted_window_stops_at_the_nearest_recorded_hole() {
    let st = MemoryStore::default();
    let w = ws();
    block_on(async {
        st.apply(&w, PersistOp::Conversations(vec![conv("c1", "a")]))
            .await
            .unwrap();
        st.apply(
            &w,
            PersistOp::Messages {
                conversation: cid("c1"),
                messages: vec![
                    msg("c1", "1.000001", "below"),
                    msg("c1", "2.000001", "below too"),
                    msg("c1", "10.000001", "above"),
                    msg("c1", "11.000001", "newest"),
                ],
            },
        )
        .await
        .unwrap();
        // Nothing is known between 2 and 10.
        st.apply(
            &w,
            PersistOp::AddGap(domain::Gap {
                conversation: cid("c1"),
                after: domain::test_support::ts("2.000001"),
                before: domain::test_support::ts("10.000001"),
            }),
        )
        .await
        .unwrap();
    });
    let c = block_on(cache::load(&st, &w, 50, true));
    let shown: Vec<_> = c.messages.iter().map(|m| m.text.to_string()).collect();
    assert_eq!(shown, ["above", "newest"], "no hole painted as contiguous");
}
