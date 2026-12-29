//! Backend contract suite: every `Store` implementation runs each case.

use std::sync::Arc;

use domain::test_support::{cid, cmid, conv, msg, ts, uid};
use domain::{
    ComposedText, DraftKey, EmojiRef, FileId, FileKind, FileRef, Gap, Has, LocalSchedule,
    LocalScheduleState, Message, MessageId, OutboxItem, OutboxState, PersistOp, ProviderExt,
    Reaction, ScheduleId, SearchQuery, Upload,
};
use settings::WorkspaceKey;

use crate::Store;

fn ws(id: &str) -> WorkspaceKey {
    WorkspaceKey::new("fake", id)
}

// Every case is an `async fn` over the store under test and never blocks, so
// any executor can drive it. These macros name the cases for a test crate; the
// crate picks the executor and builds the store with an (async) factory.
//
//   contract_tests!(#[tokio::test], make);                      // async test fns
//   contract_tests!(#[wasm_bindgen_test], make);                // browser
//   contract_tests!(#[test], run = futures::executor::block_on, make);
//
// `make` is `async fn() -> S` where `&*S` coerces to `&dyn Store`.

/// Calls `$cb!{ $($pre)* ; case, case, ... }` with every store case name.
#[macro_export]
macro_rules! contract_cases {
    ($cb:path, $($pre:tt)*) => {
        $cb! { $($pre)* ;
        channel_window_hides_unbroadcast_replies,
        thread_returns_root_then_replies_ascending,
        thread_ignores_unrelated_messages_and_keeps_limit,
        replace_message_updates_in_place,
        notice_flag_round_trips_and_defaults_false,
        replace_without_client_msg_id_keeps_the_stored_one,
        reactions_replace_whole_set,
        thread_summary_updates_root,
        gaps_add_and_close_split,
        latest_all_lists_each_conversation,
        latest_all_ignores_unbroadcast_replies,
        outbox_round_trip_ordered,
        drafts_put_and_blank_deletes,
        search_finds_plain_text,
        edit_updates_search_text,
        message_lookup_by_ts,
        messages_by_ids_keep_order_skip_missing_and_chunk,
        equivalent_timestamps_are_one_message,
        drafts_keep_the_latest_edit_time,
        drafts_treat_equal_thread_timestamps_as_one,
        sidebar_collapsed_round_trip_and_expand_deletes,
        last_open_round_trip_replace_and_clear,
        drafts_synced_at_round_trip_and_wipe,
        wipe_removes_one_workspace_only,
        local_schedules_round_trip_ordered,
        local_schedule_refuses_an_upload_held_in_memory,
        local_notify_prefs_round_trip_and_default_deletes,
        local_notify_extras_round_trip_and_default_deletes,
        local_starred_round_trip_and_unstar_deletes,
        local_previews_collapsed_round_trip_and_expand_deletes,
        messages_after_ascending_excludes_replies,
        recent_emoji_most_recent_first_capped,
        recent_searches_order_dedup_cap_clear,
        search_filtered_by_author_conversation_and_dates,
        search_filtered_empty_text_lists_newest,
        search_filtered_sorts_by_time,
        search_filtered_has_file,
        search_filtered_is_thread,
        search_filtered_exclude_authors,
        search_filtered_negative_word,
        search_filtered_negative_only_with_filter,
        wipe_clears_local_schedules_and_recent_emoji,
        wipe_clears_recent_searches,
        local_reminders_round_trip_and_wipe,
        user_groups_replace_whole_set_per_workspace_and_wipe,
        user_group_upsert_and_remove_change_one_group,
        conversation_files_newest_first,
        conversation_files_pages_are_bounded,
        conversation_files_ties_never_skip,
        unparsable_ts_messages_stay_distinct,
        read_marker_at_latest_clears_stored_counts,
        thread_mentions_survive_a_reload_and_a_read_marker,
        read_marker_below_latest_keeps_stored_counts,
        mark_unread_survives_a_reload,
        jumped_page_below_history_records_the_hole,
        jumped_page_above_history_records_the_hole,
        contiguous_jumped_page_records_no_gap,
        newer_pages_move_then_close_the_hole,
        a_live_post_after_a_jump_records_the_hole,
        a_send_after_a_jump_records_the_hole,
        a_newest_page_above_stored_rows_records_the_hole,
        a_newest_page_over_joined_rows_records_no_gap,
        a_catch_up_closes_the_hole_of_a_newest_page,
        live_post_unread_survives_a_reload,
        deleted_unread_mention_is_gone_after_a_reload,
        writes_land_in_call_order_whatever_the_poll_order,
        a_dropped_write_future_still_lands,
        latest_all_ordered_sees_the_applies_already_called,
        an_echo_and_the_server_copy_in_one_batch_keep_the_client_id
        }
    };
}

/// Calls `$cb!{ $($pre)* ; case, ... }` with every vector-index case name.
#[macro_export]
macro_rules! vector_contract_cases {
    ($cb:path, $($pre:tt)*) => {
        $cb! { $($pre)* ;
        vectors_round_trip_newest_first,
        vectors_model_change_rebuilds,
        vectors_pending_resumes_after_a_cursor,
        vectors_cap_bounds_the_index,
        vectors_cap_holds_after_deletes_reputs_and_clear,
        vectors_follow_edits_and_deletes,
        vectors_clear_removes_one_workspace,
        vectors_stored_counts_every_model
        }
    };
}

/// One test per store case. See the module notes for the three forms.
#[macro_export]
macro_rules! contract_tests {
    (#[$attr:meta], $make:expr) => {
        $crate::contract_cases!($crate::__contract_gen, @async $attr, store, $make);
    };
    (#[$attr:meta], run = $run:expr, $make:expr) => {
        $crate::contract_cases!($crate::__contract_gen, @sync $attr, store, $run, $make);
    };
}

/// One test per vector-index case; the store under test is also the index.
#[macro_export]
macro_rules! vector_contract_tests {
    (#[$attr:meta], $make:expr) => {
        $crate::vector_contract_cases!($crate::__contract_gen, @async $attr, vectors, $make);
    };
    (#[$attr:meta], run = $run:expr, $make:expr) => {
        $crate::vector_contract_cases!($crate::__contract_gen, @sync $attr, vectors, $run, $make);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __contract_gen {
    (@async $attr:meta, $kind:ident, $make:expr ; $($name:ident),* $(,)?) => {$(
        #[$attr]
        async fn $name() {
            let s = ($make)().await;
            $crate::__contract_call!($kind, $name, s).await;
        }
    )*};
    (@sync $attr:meta, $kind:ident, $run:expr, $make:expr ; $($name:ident),* $(,)?) => {$(
        #[$attr]
        fn $name() {
            ($run)(async {
                let s = ($make)().await;
                $crate::__contract_call!($kind, $name, s).await;
            });
        }
    )*};
}

#[doc(hidden)]
#[macro_export]
macro_rules! __contract_call {
    (store, $name:ident, $s:ident) => {
        $crate::contract::$name(&*$s)
    };
    (vectors, $name:ident, $s:ident) => {
        $crate::contract::$name(&*$s, &*$s)
    };
}

async fn put(s: &dyn Store, w: &WorkspaceKey, c: &str, messages: Vec<Message>) {
    s.apply(
        w,
        PersistOp::Messages {
            conversation: cid(c),
            messages,
        },
    )
    .await
    .unwrap();
}

/// `latest_all` reads the conversation list from the store's conversations.
async fn put_conv(s: &dyn Store, w: &WorkspaceKey, c: &str) {
    s.apply(w, PersistOp::Conversations(vec![conv(c, c)]))
        .await
        .unwrap();
}

fn reply(c: &str, t: &str, root: &str, text: &str, broadcast: bool) -> Message {
    let mut m = msg(c, t, text);
    m.thread_root = Some(ts(root));
    m.broadcast = broadcast;
    m
}

fn tss(v: &[Message]) -> Vec<String> {
    v.iter().map(|m| m.id.ts.0.to_string()).collect()
}

fn gap(a: &str, b: &str) -> Gap {
    Gap {
        conversation: cid("C1"),
        after: ts(a),
        before: ts(b),
    }
}

fn outbox_item(id: &str, created_ms: i64, text: &str) -> OutboxItem {
    OutboxItem {
        id: cmid(id),
        conversation: cid("C1"),
        thread: None,
        broadcast: false,
        text: Arc::from(text),
        created_ms,
        attempts: 0,
        state: OutboxState::Queued,
    }
}

pub async fn channel_window_hides_unbroadcast_replies(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "root"),
            reply("C1", "2.000000", "1.000000", "quiet", false),
            reply("C1", "3.000000", "1.000000", "loud", true),
            msg("C1", "4.000000", "plain"),
        ],
    )
    .await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(tss(&got), ["4.000000", "3.000000", "1.000000"]);
}

/// A provider notice keeps its flag through the store; a plain message reads
/// back as not a notice.
pub async fn notice_flag_round_trips_and_defaults_false(s: &dyn Store) {
    let w = ws("a");
    let mut note = msg("C1", "1.000000", "Ana started a call");
    note.author = None;
    note.notice = true;
    put(s, &w, "C1", vec![note, msg("C1", "2.000000", "hi")]).await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(tss(&got), ["2.000000", "1.000000"]);
    assert!(!got[0].notice);
    assert!(got[1].notice);
    let one = s
        .message(&w, &cid("C1"), &ts("1.000000"))
        .await
        .unwrap()
        .unwrap();
    assert!(one.notice);
}

pub async fn thread_returns_root_then_replies_ascending(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            reply("C1", "4.000000", "1.000000", "r3", false),
            msg("C1", "1.000000", "root"),
            reply("C1", "3.000000", "1.000000", "r2", true),
            reply("C1", "2.000000", "1.000000", "r1", false),
            msg("C1", "5.000000", "other"),
            reply("C1", "6.000000", "5.000000", "elsewhere", false),
        ],
    )
    .await;
    let got = s.thread(&w, &cid("C1"), &ts("1.000000"), 10).await.unwrap();
    assert_eq!(tss(&got), ["1.000000", "2.000000", "3.000000", "4.000000"]);
    let got = s.thread(&w, &cid("C1"), &ts("1.000000"), 2).await.unwrap();
    assert_eq!(tss(&got), ["1.000000", "2.000000"]);
}

/// A root, its replies, unrelated messages in the same conversation and the
/// same ts in another one: exactly the root then its replies, in order, under
/// the limit. A root that stores its own ts as `thread_ts` appears once.
pub async fn thread_ignores_unrelated_messages_and_keeps_limit(s: &dyn Store) {
    let w = ws("a");
    let mut root = msg("C1", "10.000000", "root");
    root.thread_root = Some(ts("10.000000"));
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "9.000000", "before"),
            reply("C1", "13.000000", "10.000000", "r3", false),
            root,
            reply("C1", "11.000000", "10.000000", "r1", true),
            reply("C1", "12.000000", "10.000000", "r2", false),
            msg("C1", "14.000000", "after"),
            reply("C1", "15.000000", "14.000000", "other reply", false),
        ],
    )
    .await;
    put(
        s,
        &w,
        "C2",
        vec![
            msg("C2", "10.000000", "same ts elsewhere"),
            reply("C2", "11.500000", "10.000000", "reply elsewhere", false),
        ],
    )
    .await;
    let c1 = cid("C1");
    let got = s.thread(&w, &c1, &ts("10.000000"), 10).await.unwrap();
    assert_eq!(
        tss(&got),
        ["10.000000", "11.000000", "12.000000", "13.000000"]
    );
    let got = s.thread(&w, &c1, &ts("10.000000"), 3).await.unwrap();
    assert_eq!(tss(&got), ["10.000000", "11.000000", "12.000000"]);
    let got = s.thread(&w, &c1, &ts("14.000000"), 10).await.unwrap();
    assert_eq!(tss(&got), ["14.000000", "15.000000"]);
    assert!(
        s.thread(&w, &c1, &ts("99.000000"), 10)
            .await
            .unwrap()
            .is_empty()
    );
    let got = s
        .thread(&w, &cid("C2"), &ts("10.000000"), 10)
        .await
        .unwrap();
    assert_eq!(tss(&got), ["10.000000", "11.500000"]);
}

pub async fn replace_message_updates_in_place(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.000000", "old")]).await;
    let mut n = msg("C1", "1.000000", "new");
    n.files = Arc::from([FileRef {
        id: FileId(Arc::from("F1")),
        name: Arc::from("a.png"),
        title: None,
        mime: Arc::from("image/png"),
        size: 3,
        kind: FileKind::Image,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }]);
    s.apply(&w, PersistOp::ReplaceMessage(n)).await.unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(&*got[0].text, "new");
    assert_eq!(got[0].id.ts, ts("1.000000"));
    assert_eq!(got[0].files.len(), 1);
}

pub async fn replace_without_client_msg_id_keeps_the_stored_one(s: &dyn Store) {
    let w = ws("a");
    let mut a = msg("C1", "1.000000", "old");
    a.client_msg_id = Some(cmid("cm"));
    put(s, &w, "C1", vec![a]).await;
    s.apply(&w, PersistOp::ReplaceMessage(msg("C1", "1.000000", "new")))
        .await
        .unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(&*got[0].text, "new");
    assert_eq!(got[0].client_msg_id, Some(cmid("cm")));
    put(s, &w, "C1", vec![msg("C1", "1.000000", "newer")]).await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(&*got[0].text, "newer");
    assert_eq!(got[0].client_msg_id, Some(cmid("cm")));
    let mut b = msg("C1", "1.000000", "newest");
    b.client_msg_id = Some(cmid("other"));
    s.apply(&w, PersistOp::ReplaceMessage(b)).await.unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got[0].client_msg_id, Some(cmid("other")));
}

pub async fn reactions_replace_whole_set(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.000000", "x")]).await;
    let r = |code: &str, count: u32| Reaction {
        emoji: EmojiRef {
            shortcode: Arc::from(code),
            unicode: None,
            skin_tone: None,
        },
        count,
        users: Arc::from([uid("u1")]),
        me: false,
    };
    let id = domain::test_support::mid("C1", "1.000000");
    s.apply(
        &w,
        PersistOp::Reactions {
            id: id.clone(),
            reactions: Arc::from([r("a", 1), r("b", 2)]),
        },
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::Reactions {
            id,
            reactions: Arc::from([r("c", 3)]),
        },
    )
    .await
    .unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got[0].reactions.len(), 1);
    assert_eq!(&*got[0].reactions[0].emoji.shortcode, "c");
    assert_eq!(got[0].reactions[0].count, 3);
}

pub async fn thread_summary_updates_root(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.000000", "root")]).await;
    s.apply(
        &w,
        PersistOp::ThreadSummary {
            root: domain::test_support::mid("C1", "1.000000"),
            reply_count: 4,
            latest_reply: Some(ts("9.000000")),
            reply_users: std::sync::Arc::from([
                domain::test_support::uid("u2"),
                domain::test_support::uid("u3"),
            ]),
        },
    )
    .await
    .unwrap();
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got[0].reply_count, 4);
    assert_eq!(got[0].latest_reply, Some(ts("9.000000")));
    assert_eq!(
        &*got[0].reply_users,
        &[
            domain::test_support::uid("u2"),
            domain::test_support::uid("u3")
        ]
    );
}

pub async fn gaps_add_and_close_split(s: &dyn Store) {
    let w = ws("a");
    s.apply(&w, PersistOp::AddGap(gap("1.000000", "10.000000")))
        .await
        .unwrap();
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("1.000000", "10.000000")]
    );
    s.apply(&w, PersistOp::CloseGap(gap("3.000000", "5.000000")))
        .await
        .unwrap();
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("1.000000", "3.000000"), gap("5.000000", "10.000000")]
    );
    assert!(s.gaps(&w, &cid("C2")).await.unwrap().is_empty());
}

pub async fn latest_all_lists_each_conversation(s: &dyn Store) {
    let w = ws("a");
    put_conv(s, &w, "C1").await;
    put_conv(s, &w, "C2").await;
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "1.000000", "a"), msg("C1", "7.000000", "b")],
    )
    .await;
    put(s, &w, "C2", vec![msg("C2", "3.000000", "c")]).await;
    let all = s.latest_all(&w).await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[&cid("C1")], ts("7.000000"));
    assert_eq!(all[&cid("C2")], ts("3.000000"));
}

pub async fn latest_all_ignores_unbroadcast_replies(s: &dyn Store) {
    let w = ws("a");
    put_conv(s, &w, "C1").await;
    put_conv(s, &w, "C2").await;
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "a"),
            reply("C1", "9.000000", "1.000000", "r", false),
        ],
    )
    .await;
    put(
        s,
        &w,
        "C2",
        vec![
            msg("C2", "1.000000", "a"),
            reply("C2", "9.000000", "1.000000", "r", true),
        ],
    )
    .await;
    let all = s.latest_all(&w).await.unwrap();
    assert_eq!(all[&cid("C1")], ts("1.000000"));
    assert_eq!(all[&cid("C2")], ts("9.000000"));
}

pub async fn outbox_round_trip_ordered(s: &dyn Store) {
    let w = ws("a");
    s.outbox_put(&w, outbox_item("c", 30, "c")).await.unwrap();
    s.outbox_put(&w, outbox_item("a", 10, "a")).await.unwrap();
    s.outbox_put(&w, outbox_item("b", 20, "b")).await.unwrap();
    let ids = |v: &[OutboxItem]| v.iter().map(|i| i.id.0.to_string()).collect::<Vec<_>>();
    assert_eq!(ids(&s.outbox(&w).await.unwrap()), ["a", "b", "c"]);
    let mut b2 = outbox_item("b", 20, "b2");
    b2.attempts = 2;
    b2.state = OutboxState::Failed("no".into());
    s.outbox_put(&w, b2.clone()).await.unwrap();
    let got = s.outbox(&w).await.unwrap();
    assert_eq!(got.len(), 3);
    assert_eq!(got[1], b2);
    s.outbox_remove(&w, &cmid("a")).await.unwrap();
    assert_eq!(ids(&s.outbox(&w).await.unwrap()), ["b", "c"]);
}

pub async fn drafts_put_and_blank_deletes(s: &dyn Store) {
    let w = ws("a");
    let chan = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    let in_thread = DraftKey {
        conversation: cid("C1"),
        thread: Some(ts("1.000000")),
    };
    s.draft_put(&w, chan.clone(), Some(ComposedText::plain("hello")), 100)
        .await
        .unwrap();
    let picked = ComposedText::new(
        "ask @Ana now",
        vec![domain::ComposedSpan {
            range: 4..8,
            inline: domain::Inline::User {
                id: domain::UserId("U1".into()),
                label: Some("Ana".into()),
            },
        }],
    );
    s.draft_put(&w, in_thread.clone(), Some(picked.clone()), 200)
        .await
        .unwrap();
    assert_eq!(s.drafts(&w).await.unwrap().len(), 2);
    s.draft_put(&w, chan.clone(), Some(ComposedText::plain("  \n ")), 300)
        .await
        .unwrap();
    let left = s.drafts(&w).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, in_thread);
    assert_eq!(left[0].1, picked, "spans survive the store");
    assert_eq!(left[0].2, 200, "the edit time survives the store");
    s.draft_put(&w, in_thread, None, 400).await.unwrap();
    assert!(s.drafts(&w).await.unwrap().is_empty());
}

pub async fn search_finds_plain_text(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "deploy finished"),
            msg("C1", "2.000000", "lunch?"),
        ],
    )
    .await;
    let hits = s.search(&w, "deploy", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id.ts, ts("1.000000"));
    assert!(s.search(&w, "nothing", 10).await.unwrap().is_empty());
}

pub async fn edit_updates_search_text(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.000000", "deploy finished")]).await;
    s.apply(
        &w,
        PersistOp::EditMessage {
            id: domain::test_support::mid("C1", "1.000000"),
            text: Arc::from("lunch time"),
            plain: Arc::from("lunch time"),
            edited: ts("2.000000"),
        },
    )
    .await
    .unwrap();
    assert!(s.search(&w, "deploy", 10).await.unwrap().is_empty());
    let hits = s.search(&w, "lunch", 10).await.unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id.ts, ts("1.000000"));
}

pub async fn message_lookup_by_ts(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.000000", "hello")]).await;
    let m = s.message(&w, &cid("C1"), &ts("1.000000")).await.unwrap();
    assert_eq!(m.map(|m| m.text.to_string()), Some("hello".to_string()));
    assert!(
        s.message(&w, &cid("C1"), &ts("9.000000"))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        s.message(&w, &cid("C2"), &ts("1.000000"))
            .await
            .unwrap()
            .is_none()
    );
}

/// The batch getter answers in request order, skips what is missing and
/// reads more ids than one query holds.
pub async fn messages_by_ids_keep_order_skip_missing_and_chunk(s: &dyn Store) {
    let w = ws("a");
    let mk = |c: &str, n: usize| msg(c, &format!("{n}.000000"), &format!("{c}-{n}"));
    put(s, &w, "C1", (1..=1000).map(|n| mk("C1", n)).collect()).await;
    put(s, &w, "C2", vec![mk("C2", 5)]).await;
    let id = |c: &str, n: usize| MessageId {
        conversation: cid(c),
        ts: ts(&format!("{n}.000000")),
    };
    let got = s
        .messages_by_ids(&w, &[id("C2", 5), id("C1", 9), id("C1", 77), id("C1", 3)])
        .await
        .unwrap();
    let texts: Vec<_> = got.iter().map(|m| m.text.to_string()).collect();
    assert_eq!(texts, ["C2-5", "C1-9", "C1-77", "C1-3"]);
    let got = s
        .messages_by_ids(&w, &[id("C1", 1), id("C1", 5000), id("C3", 1), id("C1", 2)])
        .await
        .unwrap();
    let texts: Vec<_> = got.iter().map(|m| m.text.to_string()).collect();
    assert_eq!(texts, ["C1-1", "C1-2"]);
    assert!(s.messages_by_ids(&w, &[]).await.unwrap().is_empty());
    // More ids than one statement can bind, newest first.
    let ids: Vec<MessageId> = (1..=1000).rev().map(|n| id("C1", n)).collect();
    let got = s.messages_by_ids(&w, &ids).await.unwrap();
    assert_eq!(got.len(), 1000);
    assert_eq!(got[0].text.as_ref(), "C1-1000");
    assert_eq!(got[999].text.as_ref(), "C1-1");
}

/// `MessageTs` compares by numeric value, so two spellings of the same
/// instant are one message; every backend must store them as one row.
pub async fn equivalent_timestamps_are_one_message(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", vec![msg("C1", "1.5", "first")]).await;
    put(s, &w, "C1", vec![msg("C1", "1.500000", "second")]).await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id.ts, ts("1.500000"));
    // `MessageTs` equality is numeric: pin the stored TEXT spelling too.
    assert_eq!(&*got[0].id.ts.0, "1.500000");
    assert_eq!(got[0].text.as_ref(), "second");
    assert!(
        s.message(&w, &cid("C1"), &ts("1.5"))
            .await
            .unwrap()
            .is_some()
    );
}

pub async fn drafts_keep_the_latest_edit_time(s: &dyn Store) {
    let w = ws("a");
    let key = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    s.draft_put(&w, key.clone(), Some(ComposedText::plain("a")), 10)
        .await
        .unwrap();
    s.draft_put(&w, key.clone(), Some(ComposedText::plain("ab")), 20)
        .await
        .unwrap();
    let got = s.drafts(&w).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].1.text.as_ref(), got[0].2), ("ab", 20));
}

pub async fn drafts_treat_equal_thread_timestamps_as_one(s: &dyn Store) {
    let w = ws("a");
    let key = |t: &str| DraftKey {
        conversation: cid("C1"),
        thread: Some(ts(t)),
    };
    s.draft_put(&w, key("1.5"), Some(ComposedText::plain("a")), 10)
        .await
        .unwrap();
    s.draft_put(&w, key("1.500000"), Some(ComposedText::plain("ab")), 20)
        .await
        .unwrap();
    let got = s.drafts(&w).await.unwrap();
    assert_eq!(got.len(), 1, "both spellings are one draft");
    assert_eq!((got[0].1.text.as_ref(), got[0].2), ("ab", 20));
    s.draft_put(&w, key("1.5"), None, 30).await.unwrap();
    assert!(s.drafts(&w).await.unwrap().is_empty());
    s.draft_put(&w, key("2.5"), Some(ComposedText::plain("c")), 40)
        .await
        .unwrap();
    s.draft_put(&w, key("2.500000"), None, 50).await.unwrap();
    assert!(
        s.drafts(&w).await.unwrap().is_empty(),
        "cleared under the other spelling"
    );
}

pub async fn sidebar_collapsed_round_trip_and_expand_deletes(s: &dyn Store) {
    let w = ws("a");
    for (section, collapsed) in [("channels", true), ("starred", true), ("channels", true)] {
        s.sidebar_collapsed_put(&w, section.into(), collapsed)
            .await
            .unwrap();
    }
    let got = s.sidebar_collapsed(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.contains("channels") && got.contains("starred"));
    s.sidebar_collapsed_put(&w, "channels".into(), false)
        .await
        .unwrap();
    let got = s.sidebar_collapsed(&w).await.unwrap();
    assert_eq!(got.into_iter().collect::<Vec<_>>(), ["starred"]);
    assert!(s.sidebar_collapsed(&ws("b")).await.unwrap().is_empty());
}

pub async fn last_open_round_trip_replace_and_clear(s: &dyn Store) {
    let (a, b) = (ws("a"), ws("b"));
    assert_eq!(s.last_open(&a).await.unwrap(), None);
    s.last_open_put(&a, Some(cid("c1"))).await.unwrap();
    s.last_open_put(&a, Some(cid("c2"))).await.unwrap();
    s.last_open_put(&b, Some(cid("c9"))).await.unwrap();
    assert_eq!(s.last_open(&a).await.unwrap(), Some(cid("c2")));
    assert_eq!(s.last_open(&b).await.unwrap(), Some(cid("c9")));
    s.last_open_put(&a, None).await.unwrap();
    assert_eq!(s.last_open(&a).await.unwrap(), None);
    assert_eq!(s.last_open(&b).await.unwrap(), Some(cid("c9")));
    s.wipe(&b).await.unwrap();
    assert_eq!(s.last_open(&b).await.unwrap(), None);
}

pub async fn drafts_synced_at_round_trip_and_wipe(s: &dyn Store) {
    let (a, b) = (ws("a"), ws("b"));
    assert_eq!(s.drafts_synced_at(&a).await.unwrap(), None);
    s.drafts_synced_at_put(&a, 100).await.unwrap();
    s.drafts_synced_at_put(&a, 250).await.unwrap();
    s.drafts_synced_at_put(&b, 7).await.unwrap();
    assert_eq!(s.drafts_synced_at(&a).await.unwrap(), Some(250));
    assert_eq!(s.drafts_synced_at(&b).await.unwrap(), Some(7));
    s.wipe(&b).await.unwrap();
    assert_eq!(s.drafts_synced_at(&b).await.unwrap(), None);
    assert_eq!(s.drafts_synced_at(&a).await.unwrap(), Some(250));
}

pub async fn wipe_removes_one_workspace_only(s: &dyn Store) {
    let a = ws("a");
    let b = ws("b");
    for w in [&a, &b] {
        put(s, w, "C1", vec![msg("C1", "1.000000", "x")]).await;
        s.outbox_put(w, outbox_item("o", 1, "o")).await.unwrap();
        s.draft_put(
            w,
            DraftKey {
                conversation: cid("C1"),
                thread: None,
            },
            Some(ComposedText::plain("d")),
            1,
        )
        .await
        .unwrap();
        s.apply(w, PersistOp::AddGap(gap("1.000000", "2.000000")))
            .await
            .unwrap();
    }
    for w in [&a, &b] {
        s.sidebar_collapsed_put(w, "channels".into(), true)
            .await
            .unwrap();
    }
    s.wipe(&a).await.unwrap();
    assert!(s.sidebar_collapsed(&a).await.unwrap().is_empty());
    assert_eq!(s.sidebar_collapsed(&b).await.unwrap().len(), 1);
    assert!(
        s.messages_before(&a, &cid("C1"), None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(s.outbox(&a).await.unwrap().is_empty());
    assert!(s.drafts(&a).await.unwrap().is_empty());
    assert!(s.gaps(&a, &cid("C1")).await.unwrap().is_empty());
    assert_eq!(
        s.messages_before(&b, &cid("C1"), None, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(s.outbox(&b).await.unwrap().len(), 1);
    assert_eq!(s.drafts(&b).await.unwrap().len(), 1);
    assert_eq!(s.gaps(&b, &cid("C1")).await.unwrap().len(), 1);
}

fn local_schedule(id: &str, post_at: i64, thread: Option<&str>) -> LocalSchedule {
    LocalSchedule {
        id: ScheduleId(Arc::from(id)),
        conversation: cid("C1"),
        thread: thread.map(ts),
        text: Arc::from("later"),
        files: vec![Upload {
            source: domain::UploadSource::Path("/tmp/a.txt".into()),
            name: Arc::from("a.txt"),
            mime: Arc::from("text/plain"),
            size: 3,
            filetype: None,
            clip: None,
        }],
        post_at,
        created_ms: 7,
        state: LocalScheduleState::Pending,
    }
}

pub async fn local_schedules_round_trip_ordered(s: &dyn Store) {
    let w = ws("a");
    s.apply(
        &w,
        PersistOp::LocalSchedulePut(local_schedule("s2", 200, None)),
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::LocalSchedulePut(local_schedule("s1", 100, Some("1.000000"))),
    )
    .await
    .unwrap();
    let got = s.local_schedules(&w).await.unwrap();
    assert_eq!(
        got.iter().map(|l| &*l.id.0).collect::<Vec<_>>(),
        ["s1", "s2"]
    );
    assert_eq!(got[0].thread, Some(ts("1.000000")));
    assert_eq!(got[0].files.len(), 1);
    assert_eq!(got[0].files[0].name.as_ref(), "a.txt");
    assert_eq!(
        got[0].files[0].path(),
        Some(std::path::Path::new("/tmp/a.txt"))
    );
    assert_eq!(got[0].files[0].mime.as_ref(), "text/plain");
    assert_eq!(got[0].files[0].size, 3);
    assert_eq!(got[0].state, LocalScheduleState::Pending);
    // Put replaces by id.
    let mut failed = local_schedule("s1", 100, None);
    failed.state = LocalScheduleState::Failed("boom".into());
    s.apply(&w, PersistOp::LocalSchedulePut(failed))
        .await
        .unwrap();
    let got = s.local_schedules(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].state, LocalScheduleState::Failed("boom".into()));
    s.apply(
        &w,
        PersistOp::LocalScheduleRemove(ScheduleId(Arc::from("s1"))),
    )
    .await
    .unwrap();
    assert_eq!(s.local_schedules(&w).await.unwrap().len(), 1);
    assert!(s.local_schedules(&ws("b")).await.unwrap().is_empty());
}

pub async fn local_schedule_refuses_an_upload_held_in_memory(s: &dyn Store) {
    let w = ws("a");
    let mut l = local_schedule("m1", 100, None);
    l.files = vec![Upload::from_bytes(
        vec![1u8, 2, 3],
        "a.bin",
        "application/octet-stream",
    )];
    assert!(s.apply(&w, PersistOp::LocalSchedulePut(l)).await.is_err());
    assert!(s.local_schedules(&w).await.unwrap().is_empty());
}

pub async fn local_notify_prefs_round_trip_and_default_deletes(s: &dyn Store) {
    let w = ws("a");
    let nothing = domain::ConversationPrefs {
        level: domain::NotifyLevel::Nothing,
        muted: false,
    };
    let muted = domain::ConversationPrefs {
        level: domain::NotifyLevel::Default,
        muted: true,
    };
    for (c, prefs) in [("c1", nothing), ("c2", muted)] {
        s.apply(
            &w,
            PersistOp::LocalNotifyPrefsPut {
                conversation: cid(c),
                prefs,
            },
        )
        .await
        .unwrap();
    }
    let got = s.local_notify_prefs(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got.get(&cid("c1")), Some(&nothing));
    assert_eq!(got.get(&cid("c2")), Some(&muted));
    // Put replaces; the default row deletes.
    s.apply(
        &w,
        PersistOp::LocalNotifyPrefsPut {
            conversation: cid("c1"),
            prefs: muted,
        },
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::LocalNotifyPrefsPut {
            conversation: cid("c2"),
            prefs: domain::ConversationPrefs::default(),
        },
    )
    .await
    .unwrap();
    let got = s.local_notify_prefs(&w).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got.get(&cid("c1")), Some(&muted));
    assert!(s.local_notify_prefs(&ws("b")).await.unwrap().is_empty());
    // A wipe clears them.
    s.wipe(&w).await.unwrap();
    assert!(s.local_notify_prefs(&w).await.unwrap().is_empty());
}

pub async fn local_notify_extras_round_trip_and_default_deletes(s: &dyn Store) {
    let w = ws("a");
    let timed = domain::NotifyExtras {
        threads_off: false,
        sound_off: true,
        mute_until: Some(1_700_003_600),
    };
    let quiet = domain::NotifyExtras {
        threads_off: true,
        ..Default::default()
    };
    for (c, extras) in [("c1", timed), ("c2", quiet)] {
        s.apply(
            &w,
            PersistOp::LocalNotifyExtrasPut {
                conversation: cid(c),
                extras,
            },
        )
        .await
        .unwrap();
    }
    let got = s.local_notify_extras(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got.get(&cid("c1")), Some(&timed));
    assert_eq!(got.get(&cid("c2")), Some(&quiet));
    // Put replaces; the default row deletes.
    s.apply(
        &w,
        PersistOp::LocalNotifyExtrasPut {
            conversation: cid("c1"),
            extras: quiet,
        },
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::LocalNotifyExtrasPut {
            conversation: cid("c2"),
            extras: domain::NotifyExtras::default(),
        },
    )
    .await
    .unwrap();
    let got = s.local_notify_extras(&w).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got.get(&cid("c1")), Some(&quiet));
    assert!(s.local_notify_extras(&ws("b")).await.unwrap().is_empty());
    s.wipe(&w).await.unwrap();
    assert!(s.local_notify_extras(&w).await.unwrap().is_empty());
}

pub async fn local_previews_collapsed_round_trip_and_expand_deletes(s: &dyn Store) {
    let w = ws("a");
    for (c, collapsed) in [("c1", true), ("c2", true), ("c1", true)] {
        s.apply(
            &w,
            PersistOp::LocalPreviewsCollapsedPut {
                conversation: cid(c),
                collapsed,
            },
        )
        .await
        .unwrap();
    }
    let got = s.local_previews_collapsed(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.contains(&cid("c1")) && got.contains(&cid("c2")));
    s.apply(
        &w,
        PersistOp::LocalPreviewsCollapsedPut {
            conversation: cid("c1"),
            collapsed: false,
        },
    )
    .await
    .unwrap();
    let got = s.local_previews_collapsed(&w).await.unwrap();
    assert_eq!(got.len(), 1);
    assert!(got.contains(&cid("c2")));
    // Another workspace has its own flags.
    assert!(
        s.local_previews_collapsed(&ws("b"))
            .await
            .unwrap()
            .is_empty()
    );
    // A wipe clears them.
    s.wipe(&w).await.unwrap();
    assert!(s.local_previews_collapsed(&w).await.unwrap().is_empty());
}

pub async fn local_starred_round_trip_and_unstar_deletes(s: &dyn Store) {
    let w = ws("a");
    for (c, starred) in [("c1", true), ("c2", true), ("c1", true)] {
        s.apply(
            &w,
            PersistOp::LocalStarredPut {
                conversation: cid(c),
                starred,
            },
        )
        .await
        .unwrap();
    }
    let got = s.local_starred(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert!(got.contains(&cid("c1")) && got.contains(&cid("c2")));
    s.apply(
        &w,
        PersistOp::LocalStarredPut {
            conversation: cid("c1"),
            starred: false,
        },
    )
    .await
    .unwrap();
    let got = s.local_starred(&w).await.unwrap();
    assert_eq!(got.len(), 1);
    assert!(got.contains(&cid("c2")));
    // Another workspace has its own stars.
    assert!(s.local_starred(&ws("b")).await.unwrap().is_empty());
    // A wipe clears them.
    s.wipe(&w).await.unwrap();
    assert!(s.local_starred(&w).await.unwrap().is_empty());
}

pub async fn messages_after_ascending_excludes_replies(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "root"),
            reply("C1", "2.000000", "1.000000", "quiet", false),
            reply("C1", "3.000000", "1.000000", "loud", true),
            msg("C1", "4.000000", "four"),
            msg("C1", "5.000000", "five"),
        ],
    )
    .await;
    let got = s
        .messages_after(&w, &cid("C1"), &ts("1.000000"), 10)
        .await
        .unwrap();
    assert_eq!(tss(&got), ["3.000000", "4.000000", "5.000000"]);
    let got = s
        .messages_after(&w, &cid("C1"), &ts("1.000000"), 2)
        .await
        .unwrap();
    assert_eq!(tss(&got), ["3.000000", "4.000000"]);
    assert!(
        s.messages_after(&w, &cid("C1"), &ts("5.000000"), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

fn emoji(code: &str) -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from(code),
        unicode: Some(Arc::from("x")),
        skin_tone: Some(3),
    }
}

pub async fn recent_emoji_most_recent_first_capped(s: &dyn Store) {
    let w = ws("a");
    assert!(s.recent_emoji(&w, 10).await.unwrap().is_empty());
    for i in 0..40 {
        s.emoji_used(&w, emoji(&format!("e{i}")), 1000 + i)
            .await
            .unwrap();
    }
    let got = s.recent_emoji(&w, 100).await.unwrap();
    assert_eq!(got.len(), 36);
    assert_eq!(&*got[0].shortcode, "e39");
    assert_eq!(&*got[35].shortcode, "e4");
    assert_eq!(got[0].skin_tone, Some(3));
    assert_eq!(got[0].unicode.as_deref(), Some("x"));
    // Reusing an old one moves it to the front without growing the list.
    s.emoji_used(&w, emoji("e10"), 5000).await.unwrap();
    let got = s.recent_emoji(&w, 3).await.unwrap();
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["e10", "e39", "e38"]
    );
    assert_eq!(s.recent_emoji(&w, 100).await.unwrap().len(), 36);
    assert!(s.recent_emoji(&ws("b"), 10).await.unwrap().is_empty());
}

pub async fn recent_searches_order_dedup_cap_clear(s: &dyn Store) {
    let w = ws("a");
    assert!(s.recent_searches(&w, 10).await.unwrap().is_empty());
    for i in 0..12 {
        s.search_used(&w, Arc::from(format!("q{i}")), 1000 + i)
            .await
            .unwrap();
    }
    let got = s.recent_searches(&w, 100).await.unwrap();
    assert_eq!(got.len(), 10);
    assert_eq!(&*got[0], "q11");
    assert_eq!(&*got[9], "q2");
    // Reusing one (even with stray spaces) moves it to the top, no duplicate.
    s.search_used(&w, Arc::from("  q5 "), 5000).await.unwrap();
    s.search_used(&w, Arc::from("   "), 6000).await.unwrap();
    let got = s.recent_searches(&w, 3).await.unwrap();
    assert_eq!(
        got.iter().map(|q| &**q).collect::<Vec<_>>(),
        ["q5", "q11", "q10"]
    );
    assert_eq!(s.recent_searches(&w, 100).await.unwrap().len(), 10);
    assert!(s.recent_searches(&ws("b"), 10).await.unwrap().is_empty());
    s.clear_recent_searches(&w).await.unwrap();
    assert!(s.recent_searches(&w, 10).await.unwrap().is_empty());
}

pub async fn wipe_clears_recent_searches(s: &dyn Store) {
    let (a, b) = (ws("a"), ws("b"));
    for w in [&a, &b] {
        s.search_used(w, Arc::from("deploy"), 1).await.unwrap();
    }
    s.wipe(&a).await.unwrap();
    assert!(s.recent_searches(&a, 10).await.unwrap().is_empty());
    assert_eq!(s.recent_searches(&b, 10).await.unwrap().len(), 1);
}

fn by(author: &str, mut m: Message) -> Message {
    m.author = Some(uid(author));
    m
}

fn q() -> SearchQuery {
    SearchQuery::default()
}

fn date(y: i16, m: i8, d: i8) -> jiff::civil::Date {
    jiff::civil::date(y, m, d)
}

// 2024-01-01 00:00:00 UTC is 1704067200.
const D1: &str = "1704100000.000000"; // 2024-01-01
const D2: &str = "1704200000.000000"; // 2024-01-02
const D3: &str = "1704300000.000000"; // 2024-01-03

pub async fn search_filtered_by_author_conversation_and_dates(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D1, "deploy one")),
            by("u2", msg("C1", D2, "deploy two")),
            by("u1", msg("C1", D3, "deploy three")),
        ],
    )
    .await;
    put(
        s,
        &w,
        "C2",
        vec![by("u1", msg("C2", D2, "deploy elsewhere"))],
    )
    .await;
    let ids = |hits: Vec<domain::MessageHit>| {
        hits.iter()
            .map(|h| {
                let id = &h.message.id;
                format!("{}/{}", id.conversation.0, &id.ts.0[..10])
            })
            .collect::<Vec<_>>()
    };
    let mut f = q();
    f.text = Arc::from("deploy");
    f.authors = vec![uid("u1")];
    f.conversations = vec![cid("C1")];
    let got = ids(s.search_filtered(&w, &f, 10).await.unwrap());
    assert_eq!(got.len(), 2);
    assert!(got.contains(&"C1/1704100000".to_string()));
    assert!(got.contains(&"C1/1704300000".to_string()));
    // `before` and `after` are exclusive whole UTC days.
    let mut f = q();
    f.text = Arc::from("deploy");
    f.conversations = vec![cid("C1")];
    f.after = Some(date(2024, 1, 1));
    f.before = Some(date(2024, 1, 3));
    let got = ids(s.search_filtered(&w, &f, 10).await.unwrap());
    assert_eq!(got, ["C1/1704200000"]);
    let mut f = q();
    f.text = Arc::from("deploy");
    f.conversations = vec![cid("C1")];
    f.before = Some(date(2024, 1, 2));
    assert_eq!(
        ids(s.search_filtered(&w, &f, 10).await.unwrap()),
        ["C1/1704100000"]
    );
    // Other workspaces are not searched.
    assert!(
        s.search_filtered(&ws("b"), &f, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

pub async fn search_filtered_empty_text_lists_newest(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D1, "one")),
            by("u1", msg("C1", D3, "three")),
            by("u1", msg("C1", D2, "two")),
            by("u2", msg("C1", "1704400000.000000", "other")),
        ],
    )
    .await;
    let mut f = q();
    f.authors = vec![uid("u1")];
    let got = s.search_filtered(&w, &f, 2).await.unwrap();
    assert_eq!(
        got.iter()
            .map(|h| &h.message.id.ts.0[..10])
            .collect::<Vec<_>>(),
        ["1704300000", "1704200000"]
    );
    assert!(!got[0].snippet.is_empty());
    // Each hit carries its whole message: no second read to show it.
    assert_eq!(&*got[0].message.plain, "three");
    assert_eq!(got[0].message.author, Some(uid("u1")));
    assert_eq!(got[0].source, domain::HitSource::Local);
}

/// A newest or oldest sort orders the device's hits by time, with and
/// without text, so the first page holds the newest (or oldest) matches.
pub async fn search_filtered_sorts_by_time(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D2, "deploy two")),
            by("u1", msg("C1", D1, "deploy deploy deploy one")),
            by("u1", msg("C1", D3, "deploy three")),
        ],
    )
    .await;
    let days = |hits: Vec<domain::MessageHit>| {
        hits.iter()
            .map(|h| h.message.id.ts.0[..10].to_string())
            .collect::<Vec<_>>()
    };
    for text in ["deploy", ""] {
        let mut f = q();
        f.text = Arc::from(text);
        f.authors = vec![uid("u1")];
        f.sort = domain::SearchSort::Newest;
        assert_eq!(
            days(s.search_filtered(&w, &f, 2).await.unwrap()),
            ["1704300000", "1704200000"],
            "newest, text {text:?}"
        );
        f.sort = domain::SearchSort::Oldest;
        assert_eq!(
            days(s.search_filtered(&w, &f, 2).await.unwrap()),
            ["1704100000", "1704200000"],
            "oldest, text {text:?}"
        );
    }
}

pub async fn search_filtered_has_file(s: &dyn Store) {
    let w = ws("a");
    let mut with_file = by("u1", msg("C1", D1, "see attached"));
    with_file.files = Arc::from([FileRef {
        id: FileId(Arc::from("F1")),
        name: Arc::from("a.png"),
        title: None,
        mime: Arc::from("image/png"),
        size: 1,
        kind: FileKind::Image,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }]);
    let mut with_reaction = by("u1", msg("C1", D2, "see reaction"));
    with_reaction.reactions = Arc::from([Reaction {
        emoji: emoji("tada"),
        count: 1,
        users: Arc::from([uid("u1")]),
        me: false,
    }]);
    put(
        s,
        &w,
        "C1",
        vec![
            with_file,
            with_reaction,
            by("u1", msg("C1", D3, "see nothing")),
        ],
    )
    .await;
    let mut f = q();
    f.text = Arc::from("see");
    f.has = vec![Has::File];
    let got = s.search_filtered(&w, &f, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(&got[0].message.id.ts.0[..10], "1704100000");
    assert_eq!(got[0].message.files.len(), 1);
    f.has = vec![Has::Reaction];
    let got = s.search_filtered(&w, &f, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(&got[0].message.id.ts.0[..10], "1704200000");
    assert_eq!(got[0].message.reactions.len(), 1);
    f.has = vec![Has::File, Has::Reaction];
    assert!(s.search_filtered(&w, &f, 10).await.unwrap().is_empty());
}

fn day_of(h: &domain::MessageHit) -> String {
    h.message.id.ts.0[..10].to_string()
}

pub async fn search_filtered_is_thread(s: &dyn Store) {
    let w = ws("a");
    let mut root = by("u1", msg("C1", D1, "plan root"));
    root.reply_count = 2;
    let mut reply = by("u1", msg("C1", D2, "plan reply"));
    reply.thread_root = Some(ts(D1));
    put(
        s,
        &w,
        "C1",
        vec![root, reply, by("u1", msg("C1", D3, "plan alone"))],
    )
    .await;
    let mut f = q();
    f.text = Arc::from("plan");
    f.is_thread = true;
    let mut got: Vec<String> = s
        .search_filtered(&w, &f, 10)
        .await
        .unwrap()
        .iter()
        .map(day_of)
        .collect();
    got.sort();
    assert_eq!(got, ["1704100000", "1704200000"]);
    f.text = Arc::from("");
    assert_eq!(s.search_filtered(&w, &f, 10).await.unwrap().len(), 2);
    f.is_thread = false;
    assert_eq!(s.search_filtered(&w, &f, 10).await.unwrap().len(), 3);
}

pub async fn search_filtered_exclude_authors(s: &dyn Store) {
    let w = ws("a");
    let mut anon = msg("C1", D3, "ship anon");
    anon.author = None;
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D1, "ship one")),
            by("u2", msg("C1", D2, "ship two")),
            anon,
        ],
    )
    .await;
    let mut f = q();
    f.text = Arc::from("ship");
    f.exclude_authors = vec![uid("u1")];
    let mut got: Vec<String> = s
        .search_filtered(&w, &f, 10)
        .await
        .unwrap()
        .iter()
        .map(day_of)
        .collect();
    got.sort();
    assert_eq!(got, ["1704200000", "1704300000"]);
    f.text = Arc::from("");
    f.exclude_authors = vec![uid("u1"), uid("u2")];
    let got = s.search_filtered(&w, &f, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(day_of(&got[0]), "1704300000");
}

pub async fn search_filtered_negative_word(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D1, "deploy to staging")),
            by("u1", msg("C1", D2, "deploy to prod")),
            by("u1", msg("C1", D3, "deploy rolled back")),
        ],
    )
    .await;
    let days = |hits: Vec<domain::MessageHit>| {
        let mut v: Vec<String> = hits.iter().map(day_of).collect();
        v.sort();
        v
    };
    let mut f = q();
    f.text = Arc::from("deploy -staging");
    assert_eq!(
        days(s.search_filtered(&w, &f, 10).await.unwrap()),
        ["1704200000", "1704300000"]
    );
    f.text = Arc::from("deploy -\"rolled back\" -staging");
    assert_eq!(
        days(s.search_filtered(&w, &f, 10).await.unwrap()),
        ["1704200000"]
    );
}

pub async fn search_filtered_negative_only_with_filter(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            by("u1", msg("C1", D1, "deploy one")),
            by("u1", msg("C1", D2, "lunch")),
            by("u2", msg("C1", D3, "coffee")),
        ],
    )
    .await;
    let mut f = q();
    f.text = Arc::from("-deploy");
    f.authors = vec![uid("u1")];
    let got = s.search_filtered(&w, &f, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(day_of(&got[0]), "1704200000");
    f.authors = vec![];
    assert_eq!(s.search_filtered(&w, &f, 10).await.unwrap().len(), 2);
}

pub async fn wipe_clears_local_schedules_and_recent_emoji(s: &dyn Store) {
    let (a, b) = (ws("a"), ws("b"));
    for w in [&a, &b] {
        s.apply(
            w,
            PersistOp::LocalSchedulePut(local_schedule("s1", 1, None)),
        )
        .await
        .unwrap();
        s.emoji_used(w, emoji("tada"), 1).await.unwrap();
    }
    s.wipe(&a).await.unwrap();
    assert!(s.local_schedules(&a).await.unwrap().is_empty());
    assert!(s.recent_emoji(&a, 10).await.unwrap().is_empty());
    assert_eq!(s.local_schedules(&b).await.unwrap().len(), 1);
    assert_eq!(s.recent_emoji(&b, 10).await.unwrap().len(), 1);
}

pub async fn local_reminders_round_trip_and_wipe(s: &dyn Store) {
    let w = ws("a");
    let mk = |id: &str, due: Option<i64>, recurring: bool, completed: bool| domain::Reminder {
        id: domain::ReminderId(Arc::from(id)),
        text: Arc::from(format!("text {id}")),
        due,
        recurring,
        completed,
        fired: false,
        interval_secs: if recurring { 86_400 } else { 0 },
        for_user: domain::UserId(Arc::from("me")),
        link: None,
        snoozed_until: None,
    };
    let linked = domain::ReminderLink {
        message: domain::MessageId {
            conversation: domain::ConversationId(Arc::from("c1")),
            ts: domain::MessageTs(Arc::from("7.000000")),
        },
        author: Some(domain::UserId(Arc::from("u2"))),
        excerpt: Arc::from("check the contrast"),
    };
    for r in [
        domain::Reminder {
            link: Some(linked.clone()),
            ..mk("r2", Some(200), false, false)
        },
        domain::Reminder {
            snoozed_until: Some(150),
            ..mk("r1", Some(100), true, false)
        },
        mk("r3", None, false, true),
    ] {
        s.apply(&w, PersistOp::LocalReminderPut(r)).await.unwrap();
    }
    // Ordered by due (none last), then id.
    let got = s.local_reminders(&w).await.unwrap();
    let ids: Vec<&str> = got.iter().map(|r| &*r.id.0).collect();
    assert_eq!(ids, ["r1", "r2", "r3"]);
    assert_eq!(got[1].link.as_ref(), Some(&linked));
    assert!(got[0].link.is_none());
    assert_eq!(got[0].snoozed_until, Some(150));
    assert_eq!(got[1].snoozed_until, None);
    assert!(
        got[0].recurring
            && got[0].interval_secs == 86_400
            && got[2].completed
            && got[2].due.is_none()
    );
    // Put replaces; remove deletes; other workspaces are separate.
    s.apply(
        &w,
        PersistOp::LocalReminderPut(domain::Reminder {
            fired: true,
            ..mk("r2", Some(200), false, true)
        }),
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::LocalReminderRemove(domain::ReminderId(Arc::from("r1"))),
    )
    .await
    .unwrap();
    let got = s.local_reminders(&w).await.unwrap();
    assert_eq!(got.len(), 2);
    assert!(got[0].completed && got[0].fired && !got[1].fired);
    assert!(s.local_reminders(&ws("b")).await.unwrap().is_empty());
    s.wipe(&w).await.unwrap();
    assert!(s.local_reminders(&w).await.unwrap().is_empty());
}

pub async fn user_groups_replace_whole_set_per_workspace_and_wipe(s: &dyn Store) {
    let g = |id: &str, handle: &str, n: u32, mine: bool| domain::UserGroup {
        id: id.into(),
        handle: handle.into(),
        name: format!("{handle} team").into(),
        member_count: n,
        is_member: mine,
        description: format!("about {handle}").into(),
    };
    let (a, b) = (ws("a"), ws("b"));
    s.apply(
        &a,
        PersistOp::UserGroups(vec![g("S2", "eng", 3, true), g("S1", "design", 9, false)]),
    )
    .await
    .unwrap();
    s.apply(&b, PersistOp::UserGroups(vec![g("S9", "ops", 1, false)]))
        .await
        .unwrap();
    let got = s.user_groups(&a).await.unwrap();
    assert_eq!(
        got,
        vec![g("S1", "design", 9, false), g("S2", "eng", 3, true)],
        "ordered by handle"
    );
    s.apply(&a, PersistOp::UserGroups(vec![g("S3", "qa", 2, false)]))
        .await
        .unwrap();
    assert_eq!(
        s.user_groups(&a).await.unwrap(),
        vec![g("S3", "qa", 2, false)]
    );
    s.wipe(&a).await.unwrap();
    assert!(s.user_groups(&a).await.unwrap().is_empty());
    assert_eq!(s.user_groups(&b).await.unwrap().len(), 1);
}

pub async fn user_group_upsert_and_remove_change_one_group(s: &dyn Store) {
    let g = |id: &str, handle: &str, n: u32, desc: &str| domain::UserGroup {
        id: id.into(),
        handle: handle.into(),
        name: format!("{handle} team").into(),
        member_count: n,
        is_member: false,
        description: desc.into(),
    };
    let (a, b) = (ws("a"), ws("b"));
    s.apply(&a, PersistOp::UserGroups(vec![g("S1", "eng", 3, "")]))
        .await
        .unwrap();
    s.apply(&b, PersistOp::UserGroups(vec![g("S9", "ops", 1, "")]))
        .await
        .unwrap();
    // A new group is added, in handle order.
    s.apply(
        &a,
        PersistOp::UserGroupUpsert(g("S2", "design", 5, "pixels")),
    )
    .await
    .unwrap();
    assert_eq!(
        s.user_groups(&a).await.unwrap(),
        vec![g("S2", "design", 5, "pixels"), g("S1", "eng", 3, "")]
    );
    // An update replaces the group, even when its handle changed.
    s.apply(
        &a,
        PersistOp::UserGroupUpsert(g("S1", "zeta", 4, "renamed")),
    )
    .await
    .unwrap();
    assert_eq!(
        s.user_groups(&a).await.unwrap(),
        vec![
            g("S2", "design", 5, "pixels"),
            g("S1", "zeta", 4, "renamed")
        ]
    );
    s.apply(&a, PersistOp::UserGroupRemove("S2".into()))
        .await
        .unwrap();
    s.apply(&a, PersistOp::UserGroupRemove("nope".into()))
        .await
        .unwrap();
    assert_eq!(
        s.user_groups(&a).await.unwrap(),
        vec![g("S1", "zeta", 4, "renamed")]
    );
    assert_eq!(
        s.user_groups(&b).await.unwrap().len(),
        1,
        "other workspace untouched"
    );
}

fn shared(id: &str, name: &str, tombstone: bool) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from(name),
        title: None,
        mime: Arc::from("application/octet-stream"),
        size: 10,
        kind: FileKind::Other,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn with_files(mut m: Message, files: Vec<FileRef>) -> Message {
    m.files = Arc::from(files);
    m
}

fn file_ids(p: &domain::Page<domain::FileHit>) -> Vec<String> {
    p.items.iter().map(|h| h.file.id.0.to_string()).collect()
}

/// The Files tab's query: newest first, thread replies included, deleted files
/// and other conversations left out, each hit naming its sharer and message.
pub async fn conversation_files_newest_first(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            with_files(
                by("u1", msg("C1", "1.000001", "two files")),
                vec![shared("A", "a.txt", false), shared("B", "b.txt", false)],
            ),
            by("u1", msg("C1", "2.000001", "no file")),
            with_files(
                by("u2", msg("C1", "3.000001", "gone")),
                vec![shared("X", "x.txt", true)],
            ),
            with_files(
                by(
                    "u3",
                    reply("C1", "4.000001", "1.000001", "in a thread", false),
                ),
                vec![shared("C", "c.txt", false)],
            ),
        ],
    )
    .await;
    put(
        s,
        &w,
        "C2",
        vec![with_files(
            msg("C2", "5.000001", "elsewhere"),
            vec![shared("D", "d.txt", false)],
        )],
    )
    .await;
    let p = s
        .conversation_files(&w, &cid("C1"), None, 10)
        .await
        .unwrap();
    assert_eq!(file_ids(&p), ["C", "A", "B"]);
    assert_eq!(p.next, None, "everything fit in one page");
    let c = &p.items[0];
    assert_eq!(c.author, Some(uid("u3")));
    assert_eq!(c.ts, Some(ts("4.000001")));
    assert_eq!(c.conversation, Some(cid("C1")));
    assert!(
        s.conversation_files(&ws("b"), &cid("C1"), None, 10)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

/// Pages follow each other without gaps or repeats, and a page never holds
/// more than `limit` messages' files nor more than [`crate::FILES_PAGE_MAX`].
pub async fn conversation_files_pages_are_bounded(s: &dyn Store) {
    let w = ws("a");
    let messages: Vec<Message> = (1..=7)
        .map(|i| {
            with_files(
                msg("C1", &format!("{i}.000001"), "f"),
                vec![shared(&format!("F{i}"), "f.txt", false)],
            )
        })
        .collect();
    put(s, &w, "C1", messages).await;
    let c = cid("C1");
    let first = s.conversation_files(&w, &c, None, 3).await.unwrap();
    assert_eq!(file_ids(&first), ["F7", "F6", "F5"]);
    let next = first.next.clone().expect("more pages");
    let second = s
        .conversation_files(&w, &c, Some(domain::MessageTs(next)), 3)
        .await
        .unwrap();
    assert_eq!(file_ids(&second), ["F4", "F3", "F2"]);
    let third = s
        .conversation_files(&w, &c, second.next.clone().map(domain::MessageTs), 3)
        .await
        .unwrap();
    assert_eq!(file_ids(&third), ["F1"]);
    assert_eq!(third.next, None);
    // A message keeps all its files together; the page stops after it.
    put(
        s,
        &w,
        "C1",
        vec![with_files(
            msg("C1", "8.000001", "three"),
            vec![
                shared("G1", "g.txt", false),
                shared("G2", "g.txt", false),
                shared("G3", "g.txt", false),
            ],
        )],
    )
    .await;
    let p = s.conversation_files(&w, &c, None, 2).await.unwrap();
    assert_eq!(file_ids(&p), ["G1", "G2", "G3"]);
    assert!(p.next.is_some());
    // An oversized limit is clamped.
    let many: Vec<Message> = (0..crate::FILES_PAGE_MAX + 5)
        .map(|i| {
            with_files(
                msg("C9", &format!("{}.000001", 100 + i), "f"),
                vec![shared(&format!("M{i}"), "f.txt", false)],
            )
        })
        .collect();
    put(s, &w, "C9", many).await;
    let p = s
        .conversation_files(&w, &cid("C9"), None, usize::MAX)
        .await
        .unwrap();
    assert_eq!(p.items.len(), crate::FILES_PAGE_MAX);
    assert!(p.next.is_some());
}

/// Two messages whose timestamps share the same sort key (unparsable ones,
/// such as a pending local id, all sort first) straddling a page boundary:
/// the next page starts with the other one.
pub async fn conversation_files_ties_never_skip(s: &dyn Store) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![
            with_files(
                msg("C1", "pending-a", "a"),
                vec![shared("A", "a.txt", false)],
            ),
            with_files(
                msg("C1", "pending-b", "b"),
                vec![shared("B", "b.txt", false)],
            ),
            with_files(
                msg("C1", "6.000001", "c"),
                vec![shared("C", "c.txt", false)],
            ),
        ],
    )
    .await;
    let c = cid("C1");
    let mut seen = Vec::new();
    let mut cursor = None;
    for _ in 0..5 {
        let p = s.conversation_files(&w, &c, cursor, 1).await.unwrap();
        seen.extend(file_ids(&p));
        match p.next {
            Some(n) => cursor = Some(domain::MessageTs(n)),
            None => break,
        }
    }
    assert_eq!(seen, ["C", "B", "A"]);
}

/// Unparsable timestamps (a pending local id) share one numeric sort key but
/// stay distinct messages: a thread root matches by its own text, and paging
/// the channel one message at a time in either direction sees each of them.
pub async fn unparsable_ts_messages_stay_distinct(s: &dyn Store) {
    let w = ws("a");
    let c = cid("C1");
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "abc", "a"),
            msg("C1", "xyz", "x"),
            msg("C1", "6.000001", "six"),
        ],
    )
    .await;
    let thread = s.thread(&w, &c, &ts("abc"), 10).await.unwrap();
    assert_eq!(tss(&thread), ["abc"]);

    let mut seen = Vec::new();
    let mut cursor = None;
    for _ in 0..5 {
        let page = s.messages_before(&w, &c, cursor, 1).await.unwrap();
        let Some(m) = page.first() else { break };
        seen.push(m.id.ts.0.to_string());
        cursor = Some(m.id.ts.clone());
    }
    assert_eq!(seen, ["6.000001", "xyz", "abc"]);

    let mut seen = Vec::new();
    let mut cursor = ts("abc");
    for _ in 0..5 {
        let page = s.messages_after(&w, &c, &cursor, 1).await.unwrap();
        let Some(m) = page.first() else { break };
        seen.push(m.id.ts.0.to_string());
        cursor = m.id.ts.clone();
    }
    assert_eq!(seen, ["xyz", "6.000001"]);
}

async fn put_unread_conv(s: &dyn Store, w: &WorkspaceKey, latest: Option<&str>) {
    let mut c = conv("C1", "C1");
    c.latest = latest.map(ts);
    c.last_read = Some(ts("1.000000"));
    c.unread = true;
    c.mentions = 3;
    s.apply(w, PersistOp::Conversations(vec![c])).await.unwrap();
}

async fn mark(s: &dyn Store, w: &WorkspaceKey, t: &str) {
    s.apply(
        w,
        PersistOp::ReadMarker {
            conversation: cid("C1"),
            ts: ts(t),
        },
    )
    .await
    .unwrap();
}

/// A read marker at or past the stored `latest` clears the stored counts, so
/// the next cache paint does not show a conversation read before quitting as
/// unread.
pub async fn read_marker_at_latest_clears_stored_counts(s: &dyn Store) {
    let w = ws("a");
    // 10 > 5 by time, not by text.
    for (latest, marker) in [
        (Some("5.000000"), "5.000000"),
        (Some("5.000000"), "10.000000"),
        (None, "5.000000"),
    ] {
        put_unread_conv(s, &w, latest).await;
        mark(s, &w, marker).await;
        let got = s.conversations(&w).await.unwrap();
        assert_eq!(got[0].last_read, Some(ts(marker)));
        assert!(!got[0].unread, "latest {latest:?}, marker {marker}");
        assert_eq!(got[0].mentions, 0, "latest {latest:?}, marker {marker}");
    }
}

/// Thread mentions survive a reload (the cached sidebar paints the badge),
/// and a read marker at `latest` leaves them: reading the conversation does
/// not read its threads.
pub async fn thread_mentions_survive_a_reload_and_a_read_marker(s: &dyn Store) {
    let w = ws("a");
    let mut c = conv("C1", "C1");
    c.latest = Some(ts("5.000000"));
    c.thread_mentions = 2;
    s.apply(&w, PersistOp::Conversations(vec![c]))
        .await
        .unwrap();
    assert_eq!(s.conversations(&w).await.unwrap()[0].thread_mentions, 2);
    mark(s, &w, "5.000000").await;
    assert_eq!(s.conversations(&w).await.unwrap()[0].thread_mentions, 2);
}

/// A marker short of the stored `latest` leaves messages unread: the counts stay.
pub async fn read_marker_below_latest_keeps_stored_counts(s: &dyn Store) {
    let w = ws("a");
    put_unread_conv(s, &w, Some("10.000000")).await;
    mark(s, &w, "5.000000").await;
    let got = s.conversations(&w).await.unwrap();
    assert_eq!(got[0].last_read, Some(ts("5.000000")));
    assert!(got[0].unread);
    assert_eq!(got[0].mentions, 3);
}

/// "Mark unread" on a conversation stored as read: a reload returns it
/// unread, with the marker before the message and `latest` at least the
/// marked message, even when the stored `latest` trailed it.
pub async fn mark_unread_survives_a_reload(s: &dyn Store) {
    let w = ws("a");
    for stored_latest in ["2.000000", "1.000000"] {
        let mut c = conv("C1", "general");
        c.last_read = Some(ts("2.000000"));
        c.latest = Some(ts(stored_latest));
        s.apply(&w, PersistOp::Conversations(vec![c.clone()]))
            .await
            .unwrap();
        let mut st = domain::WorkspaceState::new(w.clone(), 200);
        st.conversations.insert(cid("C1"), c);
        reduce_into(
            s,
            &mut st,
            domain::Input::HistoryLoaded {
                conversation: cid("C1"),
                page: domain::HistoryPage {
                    messages: seq("C1", 1, 2),
                    has_more: false,
                    thread_read: None,
                },
            },
        )
        .await;
        reduce_into(
            s,
            &mut st,
            domain::Input::MarkUnread(domain::test_support::mid("C1", "2.000000")),
        )
        .await;
        let got = s.conversations(&w).await.unwrap();
        assert!(got[0].unread, "stored latest {stored_latest}");
        assert_eq!(got[0].last_read, Some(ts("1.000000")));
        assert_eq!(got[0].latest, Some(ts("2.000000")));
        assert_eq!(got[0].mentions, st.conversations[&cid("C1")].mentions);
    }
}

fn seq(c: &str, from: u32, to: u32) -> Vec<Message> {
    (from..=to)
        .map(|n| msg(c, &format!("{n}.000000"), "x"))
        .collect()
}

/// Reduces `input` for workspace `a` and applies its persist effects in order.
async fn reduce_into(s: &dyn Store, state: &mut domain::WorkspaceState, input: domain::Input) {
    for e in domain::reduce(state, input) {
        if let domain::Effect::Persist(op) = e {
            s.apply(&ws("a"), op).await.unwrap();
        }
    }
}

fn jump_state() -> domain::WorkspaceState {
    let mut st = domain::WorkspaceState::new(ws("a"), 200);
    st.conversations.insert(cid("C1"), conv("C1", "general"));
    st
}

fn around(from: u32, to: u32, before: bool, after: bool) -> domain::Input {
    domain::Input::AroundLoaded {
        target: domain::test_support::mid("C1", &format!("{from}.000000")),
        page: domain::AroundPage {
            messages: seq("C1", from, to),
            has_more_before: before,
            has_more_after: after,
        },
    }
}

async fn older(s: &dyn Store, oldest: &str) -> domain::sync::Older {
    let (w, c, oldest) = (ws("a"), cid("C1"), ts(oldest));
    let gaps = s.gaps(&w, &c).await.unwrap();
    let has = !s
        .messages_before(&w, &c, Some(oldest.clone()), 1)
        .await
        .unwrap()
        .is_empty();
    domain::sync::next_older(&oldest, has, &gaps)
}

/// A jumped page far below stored history is an island: the hole above it is
/// recorded, so scrolling up from the stored rows asks the remote.
pub async fn jumped_page_below_history_records_the_hole(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", seq("C1", 100, 102)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, around(10, 12, true, true)).await;
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("12.000000", "100.000000")]
    );
    assert_eq!(
        older(s, "100.000000").await,
        domain::sync::Older::Remote {
            after: Some(ts("12.000000")),
            before: ts("100.000000"),
        }
    );
}

/// A jumped page above stale stored rows records the hole below it.
pub async fn jumped_page_above_history_records_the_hole(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", seq("C1", 1, 3)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, around(50, 52, true, false)).await;
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("3.000000", "50.000000")]
    );
}

/// A page whose ends are already stored, or that reaches the live end or the
/// start of the conversation, adds no gap.
pub async fn contiguous_jumped_page_records_no_gap(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", seq("C1", 1, 30)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, around(10, 12, true, true)).await;
    assert!(s.gaps(&w, &cid("C1")).await.unwrap().is_empty());
    reduce_into(s, &mut st, around(40, 45, false, false)).await;
    assert!(s.gaps(&w, &cid("C1")).await.unwrap().is_empty());
    assert_eq!(older(s, "20.000000").await, domain::sync::Older::Store);
}

/// Scrolling down from an island moves the hole up with it and closes it
/// when the page meets stored history.
pub async fn newer_pages_move_then_close_the_hole(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", seq("C1", 100, 102)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, around(10, 12, false, true)).await;
    let newer = |from: u32, to: u32, has_more| domain::Input::NewerLoaded {
        conversation: cid("C1"),
        after: ts(&format!("{}.000000", from - 1)),
        page: domain::HistoryPage {
            messages: seq("C1", from, to),
            has_more,
            thread_read: None,
        },
    };
    reduce_into(s, &mut st, newer(13, 20, true)).await;
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("20.000000", "100.000000")]
    );
    reduce_into(s, &mut st, newer(21, 102, false)).await;
    assert!(s.gaps(&w, &cid("C1")).await.unwrap().is_empty());
}

fn newest_page(from: u32, to: u32, has_more: bool) -> domain::Input {
    domain::Input::HistoryLoaded {
        conversation: cid("C1"),
        page: domain::HistoryPage {
            messages: seq("C1", from, to),
            has_more,
            thread_read: None,
        },
    }
}

fn posted(n: u32) -> domain::Input {
    let m = msg("C1", &format!("{n}.000000"), "live");
    domain::Input::Provider(domain::ProviderEvent::MessagePosted(m))
}

/// The first post stored while the window is away from the newest messages
/// records the hole down to the rows of the jump; the next ones follow it. The
/// newest page then moves the hole's upper end down to its oldest row, and
/// filling the hole removes it.
pub async fn a_live_post_after_a_jump_records_the_hole(s: &dyn Store) {
    let (w, c) = (ws("a"), cid("C1"));
    let mut st = jump_state();
    reduce_into(s, &mut st, around(10, 12, true, true)).await;
    reduce_into(s, &mut st, posted(100)).await;
    let hole = [gap("12.000000", "100.000000")];
    assert_eq!(s.gaps(&w, &c).await.unwrap(), hole);
    reduce_into(s, &mut st, posted(101)).await;
    assert_eq!(s.gaps(&w, &c).await.unwrap(), hole);

    reduce_into(s, &mut st, domain::Input::JumpToLatest(c.clone())).await;
    reduce_into(s, &mut st, newest_page(90, 101, true)).await;
    assert_eq!(
        s.gaps(&w, &c).await.unwrap(),
        [gap("12.000000", "90.000000")]
    );
    let fill = domain::Input::GapPageLoaded {
        conversation: c.clone(),
        after: Some(ts("12.000000")),
        before: ts("90.000000"),
        page: domain::HistoryPage {
            messages: seq("C1", 13, 89),
            has_more: false,
            thread_read: None,
        },
    };
    reduce_into(s, &mut st, fill).await;
    assert!(s.gaps(&w, &c).await.unwrap().is_empty());
}

/// The user's own message sent from the detached window, whose answer comes
/// before its live event, records the hole the same way.
pub async fn a_send_after_a_jump_records_the_hole(s: &dyn Store) {
    let (w, c) = (ws("a"), cid("C1"));
    let mut st = jump_state();
    reduce_into(s, &mut st, around(10, 12, true, true)).await;
    let sent = domain::Input::SendFinished {
        conversation: c.clone(),
        id: domain::ClientMsgId("k1".into()),
        result: Ok(msg("C1", "100.000000", "mine")),
    };
    reduce_into(s, &mut st, sent).await;
    reduce_into(s, &mut st, posted(101)).await;
    assert_eq!(
        s.gaps(&w, &c).await.unwrap(),
        [gap("12.000000", "100.000000")]
    );
}

/// The newest page of a conversation with no window says how far it reaches:
/// stored rows under it are not joined, also when a live post is stored over it.
pub async fn a_newest_page_above_stored_rows_records_the_hole(s: &dyn Store) {
    let w = ws("a");
    put(s, &w, "C1", seq("C1", 1, 3)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, posted(53)).await;
    st.windows.clear();
    reduce_into(s, &mut st, newest_page(50, 52, true)).await;
    assert_eq!(
        s.gaps(&w, &cid("C1")).await.unwrap(),
        [gap("3.000000", "50.000000")]
    );
}

/// A newest page that reaches the stored rows, or the start of the
/// conversation, and posts after a jump out of a window that followed the
/// newest messages leave no gap.
pub async fn a_newest_page_over_joined_rows_records_no_gap(s: &dyn Store) {
    let (w, c) = (ws("a"), cid("C1"));
    put(s, &w, "C1", seq("C1", 1, 30)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, newest_page(20, 40, true)).await;
    assert!(s.gaps(&w, &c).await.unwrap().is_empty());
    reduce_into(s, &mut st, around(10, 12, true, true)).await;
    reduce_into(s, &mut st, posted(41)).await;
    assert!(s.gaps(&w, &c).await.unwrap().is_empty());
    reduce_into(s, &mut st, domain::Input::JumpToLatest(c.clone())).await;
    reduce_into(s, &mut st, newest_page(1, 41, false)).await;
    assert!(s.gaps(&w, &c).await.unwrap().is_empty());
}

/// A reconnect's catch-up that fetched everything a newest page left out
/// closes the hole that page recorded.
pub async fn a_catch_up_closes_the_hole_of_a_newest_page(s: &dyn Store) {
    let (w, c) = (ws("a"), cid("C1"));
    put(s, &w, "C1", seq("C1", 1, 3)).await;
    let mut st = jump_state();
    reduce_into(s, &mut st, newest_page(50, 52, true)).await;
    assert_eq!(
        s.gaps(&w, &c).await.unwrap(),
        [gap("3.000000", "50.000000")]
    );
    let job = domain::sync::CatchUpResult {
        conversation: c.clone(),
        after: ts("3.000000"),
        messages: seq("C1", 4, 52),
        gap: None,
    };
    reduce_into(s, &mut st, domain::Input::CaughtUp(job)).await;
    assert!(s.gaps(&w, &c).await.unwrap().is_empty());
}

/// Live posts in a conversation stored as read: a reload returns it unread
/// with its mentions and newest message, a marker short of the newest post
/// keeps it unread, and a marker that reaches it stores it as read.
pub async fn live_post_unread_survives_a_reload(s: &dyn Store) {
    let w = ws("a");
    let mut c = conv("C1", "general");
    c.last_read = Some(ts("4.000000"));
    c.latest = Some(ts("4.000000"));
    s.apply(&w, PersistOp::Conversations(vec![c.clone()]))
        .await
        .unwrap();
    let mut st = domain::WorkspaceState::new(w.clone(), 200);
    st.self_user = Some(uid("me"));
    st.conversations.insert(cid("C1"), c);
    let post = |m: Message| domain::Input::Provider(domain::ProviderEvent::MessagePosted(m));
    let marker = |t: &str| {
        domain::Input::Provider(domain::ProviderEvent::ReadMarker {
            conversation: cid("C1"),
            ts: ts(t),
        })
    };

    reduce_into(s, &mut st, post(msg("C1", "5.000000", "a"))).await;
    let got = s.conversations(&w).await.unwrap();
    assert!(got[0].unread);
    assert_eq!(got[0].mentions, 0);
    assert_eq!(got[0].latest, Some(ts("5.000000")));

    let mut mention = msg("C1", "6.000000", "b");
    mention.mentions = Arc::from([domain::Mention::User(uid("me"))]);
    reduce_into(s, &mut st, post(mention)).await;
    reduce_into(s, &mut st, post(msg("C1", "7.000000", "c"))).await;
    let got = s.conversations(&w).await.unwrap();
    assert!(got[0].unread);
    assert_eq!(got[0].mentions, 1);

    reduce_into(s, &mut st, marker("6.000000")).await;
    let got = s.conversations(&w).await.unwrap();
    assert!(got[0].unread, "7 is still unread");
    assert_eq!(got[0].last_read, Some(ts("6.000000")));
    assert_eq!(got[0].latest, Some(ts("7.000000")));
    assert_eq!(got[0].mentions, st.conversations[&cid("C1")].mentions);

    reduce_into(s, &mut st, marker("7.000000")).await;
    let got = s.conversations(&w).await.unwrap();
    assert!(!got[0].unread);
    assert_eq!(got[0].mentions, 0);
    assert_eq!(got[0].last_read, Some(ts("7.000000")));
}

/// A deleted unread mention leaves the stored row too: a reload does not bring
/// its badge back.
pub async fn deleted_unread_mention_is_gone_after_a_reload(s: &dyn Store) {
    let w = ws("a");
    let mut c = conv("C1", "general");
    c.last_read = Some(ts("4.000000"));
    c.latest = Some(ts("4.000000"));
    s.apply(&w, PersistOp::Conversations(vec![c.clone()]))
        .await
        .unwrap();
    let mut st = domain::WorkspaceState::new(w.clone(), 200);
    st.self_user = Some(uid("me"));
    st.conversations.insert(cid("C1"), c);
    st.windows
        .insert(cid("C1"), domain::MessageWindow::new(200));
    let mut mention = msg("C1", "6.000000", "b");
    mention.mentions = Arc::from([domain::Mention::User(uid("me"))]);
    reduce_into(
        s,
        &mut st,
        domain::Input::Provider(domain::ProviderEvent::MessagePosted(mention)),
    )
    .await;
    let got = s.conversations(&w).await.unwrap();
    assert_eq!(got[0].mentions, 1);

    let id = domain::MessageId {
        conversation: cid("C1"),
        ts: ts("6.000000"),
    };
    reduce_into(
        s,
        &mut st,
        domain::Input::Provider(domain::ProviderEvent::MessageDeleted(id)),
    )
    .await;
    let mem = &st.conversations[&cid("C1")];
    let got = s.conversations(&w).await.unwrap();
    assert_eq!(got[0].mentions, mem.mentions);
    assert_eq!(got[0].unread, mem.unread);
    assert_eq!(got[0].latest, mem.latest);
    assert_eq!(got[0].mentions, 0, "the deleted mention no longer counts");
}

// The semantic index (`VectorIndex`): every backend that keeps one runs these.

fn scope(model: &str, cap: usize) -> crate::VectorScope {
    crate::VectorScope {
        model: model.into(),
        cap,
    }
}

fn pending_ts(p: &[crate::PendingText]) -> Vec<String> {
    p.iter().map(|p| p.id.ts.0.to_string()).collect()
}

pub async fn vectors_round_trip_newest_first(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let w = ws("a");
    let sc = scope("m1", 100);
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "deploy failed on staging"),
            msg("C1", "2.000000", ""),
            msg("C1", "3.000000", "lunch at noon"),
        ],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    assert_eq!(pending_ts(&p), ["3.000000", "1.000000"]);
    assert_eq!(&*p[0].text, "lunch at noon");
    let before = v.vectors_stats(&w, &sc).await.unwrap();
    assert_eq!((before.indexed, before.total, before.bytes), (0, 2, 0));

    v.vectors_put(
        &w,
        &sc,
        vec![
            (p[0].id.clone(), vec![0.0, 1.0, 0.0]),
            (p[1].id.clone(), vec![1.0, 0.0, 0.0]),
        ],
    )
    .await
    .unwrap();
    assert!(v.vectors_pending(&w, &sc, 10).await.unwrap().is_empty());
    let after = v.vectors_stats(&w, &sc).await.unwrap();
    assert_eq!((after.indexed, after.total), (2, 2));
    assert!(after.complete());
    assert!(after.bytes >= 2 * 12, "{after:?}");

    let hits = v
        .vectors_nearest(&w, &sc, vec![0.9, 0.1, 0.0], 5)
        .await
        .unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].id.ts, ts("1.000000"));
    assert!(hits[0].score > hits[1].score);
    let one = v
        .vectors_nearest(&w, &sc, vec![0.0, 1.0, 0.0], 1)
        .await
        .unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].id.ts, ts("3.000000"));
    // Another workspace has its own index.
    let other = v.vectors_stats(&ws("b"), &sc).await.unwrap();
    assert_eq!(other.indexed, 0);
}

pub async fn vectors_model_change_rebuilds(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let w = ws("a");
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "1.000000", "one"), msg("C1", "2.000000", "two")],
    )
    .await;
    let a = scope("model-a", 100);
    let b = scope("model-b", 100);
    let p = v.vectors_pending(&w, &a, 10).await.unwrap();
    v.vectors_put(
        &w,
        &a,
        p.iter().map(|p| (p.id.clone(), vec![1.0, 0.0])).collect(),
    )
    .await
    .unwrap();
    assert_eq!(v.vectors_stats(&w, &a).await.unwrap().indexed, 2);
    // Another model's vectors do not count, and nothing of it is found.
    assert_eq!(v.vectors_stats(&w, &b).await.unwrap().indexed, 0);
    assert_eq!(v.vectors_pending(&w, &b, 10).await.unwrap().len(), 2);
    assert!(
        v.vectors_nearest(&w, &b, vec![1.0, 0.0], 5)
            .await
            .unwrap()
            .is_empty()
    );
    // The first write of the new model drops the old one's vectors.
    v.vectors_put(&w, &b, vec![(p[0].id.clone(), vec![0.0, 1.0, 0.5])])
        .await
        .unwrap();
    assert_eq!(v.vectors_stats(&w, &a).await.unwrap().indexed, 0);
    assert_eq!(v.vectors_stats(&w, &b).await.unwrap().indexed, 1);
}

pub async fn vectors_pending_resumes_after_a_cursor(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let w = ws("a");
    let sc = scope("m1", 4);
    let rows = (1..=6)
        .map(|n| msg("C1", &format!("{n}.000000"), &format!("m{n}")))
        .collect();
    put(s, &w, "C1", rows).await;
    let first = v.vectors_pending_after(&w, &sc, 2, None).await.unwrap();
    assert_eq!(pending_ts(&first), ["6.000000", "5.000000"]);
    // Nothing stored yet: the cursor alone moves the batch past the newer rows.
    let cur = first[1].cursor.clone();
    let next = v
        .vectors_pending_after(&w, &sc, 2, Some(&cur))
        .await
        .unwrap();
    assert_eq!(pending_ts(&next), ["4.000000", "3.000000"]);
    // The window is still the newest 4: the last batch holds nothing older.
    let cur = next[1].cursor.clone();
    let last = v
        .vectors_pending_after(&w, &sc, 2, Some(&cur))
        .await
        .unwrap();
    assert!(last.is_empty());
    // Indexed rows are skipped, with or without a cursor.
    v.vectors_put(&w, &sc, vec![(next[0].id.clone(), vec![1.0])])
        .await
        .unwrap();
    let all = v.vectors_pending_after(&w, &sc, 10, None).await.unwrap();
    assert_eq!(pending_ts(&all), ["6.000000", "5.000000", "3.000000"]);
    let cur = first[0].cursor.clone();
    let rest = v
        .vectors_pending_after(&w, &sc, 10, Some(&cur))
        .await
        .unwrap();
    assert_eq!(pending_ts(&rest), ["5.000000", "3.000000"]);
}

pub async fn vectors_cap_bounds_the_index(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let w = ws("a");
    let sc = scope("m1", 2);
    put(
        s,
        &w,
        "C1",
        vec![
            msg("C1", "1.000000", "old"),
            msg("C1", "2.000000", "middle"),
            msg("C1", "3.000000", "new"),
        ],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    assert_eq!(pending_ts(&p), ["3.000000", "2.000000"]);
    v.vectors_put(
        &w,
        &sc,
        p.iter().map(|p| (p.id.clone(), vec![1.0])).collect(),
    )
    .await
    .unwrap();
    let st = v.vectors_stats(&w, &sc).await.unwrap();
    assert_eq!((st.indexed, st.total), (2, 2));
    // A new message moves the window: it is pending, and once embedded the
    // oldest vector goes.
    put(s, &w, "C2", vec![msg("C2", "4.000000", "newest")]).await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    assert_eq!(pending_ts(&p), ["4.000000"]);
    v.vectors_put(&w, &sc, vec![(p[0].id.clone(), vec![1.0])])
        .await
        .unwrap();
    let st = v.vectors_stats(&w, &sc).await.unwrap();
    assert_eq!((st.indexed, st.total), (2, 2));
    let all = v.vectors_nearest(&w, &sc, vec![1.0], 10).await.unwrap();
    let mut kept: Vec<String> = all.iter().map(|h| h.id.ts.0.to_string()).collect();
    kept.sort();
    assert_eq!(kept, ["3.000000", "4.000000"]);
}

pub async fn vectors_cap_holds_after_deletes_reputs_and_clear(
    s: &dyn Store,
    v: &dyn crate::VectorIndex,
) {
    let w = ws("a");
    let sc = scope("m1", 2);
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "1.000000", "a"), msg("C1", "2.000000", "b")],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    let rows = || {
        p.iter()
            .map(|p| (p.id.clone(), vec![1.0]))
            .collect::<Vec<_>>()
    };
    // Writing the same vectors again replaces them: still two.
    v.vectors_put(&w, &sc, rows()).await.unwrap();
    v.vectors_put(&w, &sc, rows()).await.unwrap();
    assert_eq!(v.vectors_stats(&w, &sc).await.unwrap().indexed, 2);
    // A deleted message drops its vector; new messages move the window.
    s.apply(
        &w,
        PersistOp::DeleteMessage(domain::test_support::mid("C1", "2.000000")),
    )
    .await
    .unwrap();
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "3.000000", "c"), msg("C1", "4.000000", "d")],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    v.vectors_put(
        &w,
        &sc,
        p.iter().map(|p| (p.id.clone(), vec![1.0])).collect(),
    )
    .await
    .unwrap();
    let all = v.vectors_nearest(&w, &sc, vec![1.0], 10).await.unwrap();
    let mut kept: Vec<String> = all.iter().map(|h| h.id.ts.0.to_string()).collect();
    kept.sort();
    assert_eq!(kept, ["3.000000", "4.000000"]);
    // After a clear the count starts again from zero.
    v.vectors_clear(&w).await.unwrap();
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "5.000000", "e"), msg("C1", "6.000000", "f")],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    v.vectors_put(
        &w,
        &sc,
        p.iter().map(|p| (p.id.clone(), vec![1.0])).collect(),
    )
    .await
    .unwrap();
    let all = v.vectors_nearest(&w, &sc, vec![1.0], 10).await.unwrap();
    assert_eq!(all.len(), 2);
}

pub async fn vectors_follow_edits_and_deletes(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let w = ws("a");
    let sc = scope("m1", 100);
    put(
        s,
        &w,
        "C1",
        vec![msg("C1", "1.000000", "one"), msg("C1", "2.000000", "two")],
    )
    .await;
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    v.vectors_put(
        &w,
        &sc,
        p.iter().map(|p| (p.id.clone(), vec![1.0])).collect(),
    )
    .await
    .unwrap();
    s.apply(
        &w,
        PersistOp::EditMessage {
            id: domain::test_support::mid("C1", "1.000000"),
            text: Arc::from("uno"),
            plain: Arc::from("uno"),
            edited: ts("5.000000"),
        },
    )
    .await
    .unwrap();
    let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
    assert_eq!(pending_ts(&p), ["1.000000"]);
    assert_eq!(&*p[0].text, "uno");
    s.apply(
        &w,
        PersistOp::DeleteMessage(domain::test_support::mid("C1", "2.000000")),
    )
    .await
    .unwrap();
    let st = v.vectors_stats(&w, &sc).await.unwrap();
    assert_eq!((st.indexed, st.total), (0, 1));
    // A vector for a message no longer stored is not kept.
    v.vectors_put(
        &w,
        &sc,
        vec![(domain::test_support::mid("C1", "2.000000"), vec![1.0])],
    )
    .await
    .unwrap();
    assert_eq!(v.vectors_stats(&w, &sc).await.unwrap().indexed, 0);
}

pub async fn vectors_clear_removes_one_workspace(s: &dyn Store, v: &dyn crate::VectorIndex) {
    let sc = scope("m1", 100);
    for id in ["a", "b"] {
        let w = ws(id);
        put(s, &w, "C1", vec![msg("C1", "1.000000", "one")]).await;
        let p = v.vectors_pending(&w, &sc, 10).await.unwrap();
        v.vectors_put(&w, &sc, vec![(p[0].id.clone(), vec![1.0])])
            .await
            .unwrap();
    }
    v.vectors_clear(&ws("a")).await.unwrap();
    let a = v.vectors_stats(&ws("a"), &sc).await.unwrap();
    assert_eq!((a.indexed, a.total, a.bytes), (0, 1, 0));
    assert_eq!(v.vectors_stats(&ws("b"), &sc).await.unwrap().indexed, 1);
}

pub async fn vectors_stored_counts_every_model(s: &dyn Store, v: &dyn crate::VectorIndex) {
    vectors_clear_removes_one_workspace(s, v).await;
    let left = v.vectors_stored(&ws("b")).await.unwrap();
    assert_eq!(left.indexed, 1);
    assert!(left.bytes > 0);
    let gone = v.vectors_stored(&ws("a")).await.unwrap();
    assert_eq!((gone.indexed, gone.bytes), (0, 0));
}

/// A write starts when it is called: call order is write order, whichever
/// future is polled first.
pub async fn writes_land_in_call_order_whatever_the_poll_order(s: &dyn Store) {
    let w = ws("a");
    let put = s.outbox_put(&w, outbox_item("a", 10, "a"));
    let remove = s.outbox_remove(&w, &cmid("a"));
    // The later call is polled first.
    let (removed, put) = futures::future::join(remove, put).await;
    removed.unwrap();
    put.unwrap();
    assert!(s.outbox(&w).await.unwrap().is_empty());
    // And the other way round: the remove came first, so the put stays.
    let remove = s.outbox_remove(&w, &cmid("b"));
    let put = s.outbox_put(&w, outbox_item("b", 20, "b"));
    let (put, removed) = futures::future::join(put, remove).await;
    put.unwrap();
    removed.unwrap();
    let ids: Vec<_> = s
        .outbox(&w)
        .await
        .unwrap()
        .iter()
        .map(|i| i.id.clone())
        .collect();
    assert_eq!(ids, [cmid("b")]);
}

/// A write whose future is dropped unpolled (or after one poll) still lands.
pub async fn a_dropped_write_future_still_lands(s: &dyn Store) {
    let w = ws("a");
    drop(s.outbox_put(&w, outbox_item("a", 10, "a")));
    drop(s.apply(
        &w,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "1.000000", "kept")],
        },
    ));
    // A later write completes after the dropped ones (writes keep call order).
    s.outbox_put(&w, outbox_item("b", 20, "b")).await.unwrap();
    s.apply(
        &w,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "2.000000", "after")],
        },
    )
    .await
    .unwrap();
    let ids: Vec<_> = s
        .outbox(&w)
        .await
        .unwrap()
        .iter()
        .map(|i| i.id.0.to_string())
        .collect();
    assert_eq!(ids, ["a", "b"]);
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(tss(&got), ["2.000000", "1.000000"]);
}

/// `latest_all_ordered` sees every apply made before the call, even when the
/// applies are not awaited and the read is polled first.
pub async fn latest_all_ordered_sees_the_applies_already_called(s: &dyn Store) {
    let w = ws("a");
    put_conv(s, &w, "C1").await;
    let apply = s.apply(
        &w,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: vec![msg("C1", "5.000000", "x")],
        },
    );
    let latest = s.latest_all_ordered(&w);
    let (latest, applied) = futures::future::join(latest, apply).await;
    applied.unwrap();
    assert_eq!(latest.unwrap().get(&cid("C1")), Some(&ts("5.000000")));
}

/// A local echo (with its client id) and the server copy (without) of one
/// message in the same batch: the stored row has the server copy's content and
/// the client id, whichever comes first.
pub async fn an_echo_and_the_server_copy_in_one_batch_keep_the_client_id(s: &dyn Store) {
    let w = ws("a");
    let mut echo = msg("C1", "1.000000", "echo");
    echo.client_msg_id = Some(cmid("cm1"));
    put(s, &w, "C1", vec![echo, msg("C1", "1.000000", "server")]).await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(&*got[0].text, "server");
    assert_eq!(got[0].client_msg_id, Some(cmid("cm1")));

    let mut echo = msg("C1", "2.000000", "echo");
    echo.client_msg_id = Some(cmid("cm2"));
    put(s, &w, "C1", vec![msg("C1", "2.000000", "server"), echo]).await;
    let got = s.messages_before(&w, &cid("C1"), None, 10).await.unwrap();
    let two = got.iter().find(|m| m.id.ts == ts("2.000000")).unwrap();
    assert_eq!(&*two.text, "echo");
    assert_eq!(two.client_msg_id, Some(cmid("cm2")));
}
