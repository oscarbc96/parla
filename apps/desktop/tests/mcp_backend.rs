//! `AppBackend` over the workspace sessions: tools over the real
//! IPC socket see the session state, sends take the composer path, reads go
//! store first, and nothing waits for a provider on the main thread.

use crate::support;

use std::sync::Arc;
use std::time::Duration;

use crate::support::mcp_env::{settings_json, start, start_with};
use crate::support::{key, settle, settle_until};
use domain::test_support::{cid, conv, member, msg};
use domain::{DeliveryState, ProviderEvent};
use gpui::TestAppContext;
use mcp::backend::Backend as _;
use parla::mcp_backend::{AppBackend, Hop};
use serde_json::json;

#[gpui::test]
async fn get_unreads_over_ipc_matches_session_state(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    let listed = m
        .call("list_channels", json!({ "workspace": "fake/w1" }))
        .await;
    assert!(listed.to_string().contains("D1"), "{listed}");
    let session_has = m.w.read_with(cx, |w, cx| {
        w.session(&key("w1"))
            .unwrap()
            .read(cx)
            .state()
            .conversations
            .contains_key(&cid("D1"))
    });
    assert!(session_has);
    let unreads = m.call("get_unreads", json!({})).await;
    assert!(unreads.get("error").is_none(), "{unreads}");
}

fn open_d1(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) {
    let s = m.w.read_with(cx, |w, _| w.session(&key("w1")).unwrap());
    s.update(cx, |s, cx| s.open(cid("D1"), cx));
    // The window loads from the store on another thread: wait for it.
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().windows.contains_key(&cid("D1")))
    });
}

fn d1_texts(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) -> Vec<(String, bool)> {
    m.w.read_with(cx, |w, cx| {
        let s = w.session(&key("w1")).unwrap();
        let st = s.read(cx).state();
        st.windows[&cid("D1")]
            .messages()
            .iter()
            .map(|m| {
                (
                    m.text.to_string(),
                    matches!(m.state, DeliveryState::Delivered),
                )
            })
            .collect()
    })
}

#[gpui::test]
async fn agent_send_uses_outbox_and_dedupes_echo(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let r = m
        .call(
            "send_message",
            json!({ "workspace": "fake/w1", "conversation": "D1", "text": "hello agent" }),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");
    // The provider's echo arrives as a live event, from another thread: wait
    // until the row is delivered and the outbox is drained.
    settle_until(cx, |cx| {
        d1_texts(&m, cx)
            .iter()
            .any(|(t, ok)| t == "hello agent" && *ok)
            && m.w.read_with(cx, |w, cx| {
                w.session(&key("w1"))
                    .unwrap()
                    .read(cx)
                    .state()
                    .outbox()
                    .is_empty()
            })
    });
    // The provider's echo arrives as a live event.
    let sent: Vec<_> = m.env.providers[0]
        .calls()
        .into_iter()
        .filter(|c| format!("{c:?}").contains("hello agent"))
        .collect();
    assert_eq!(sent.len(), 1, "one provider send");
    let rows = d1_texts(&m, cx);
    assert_eq!(
        rows.iter().filter(|(t, _)| t == "hello agent").count(),
        1,
        "{rows:?}"
    );
    assert!(
        rows.iter().any(|(t, ok)| t == "hello agent" && *ok),
        "{rows:?}"
    );
    m.w.read_with(cx, |w, cx| {
        let s = w.session(&key("w1")).unwrap();
        assert!(s.read(cx).state().outbox().is_empty(), "outbox drained");
    });
}

#[gpui::test]
async fn agent_send_offline_is_queued_and_reported(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    m.env.providers[0].push(ProviderEvent::Disconnected);
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1")).unwrap().read(cx).state().connection
                == domain::Connection::Offline
        })
    });
    let r = m
        .call(
            "send_message",
            json!({ "workspace": "fake/w1", "conversation": "D1", "text": "later please" }),
        )
        .await;
    assert!(r.to_string().contains("queued"), "told it is queued: {r}");
    assert!(r.to_string().contains("offline"), "{r}");
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .outbox()
                .len()
                == 1
        })
    });
    m.w.read_with(cx, |w, cx| {
        let s = w.session(&key("w1")).unwrap();
        let st = s.read(cx).state();
        assert_eq!(st.outbox().len(), 1, "left in the outbox");
        assert_eq!(&*st.outbox()[0].text, "later please");
    });
    assert!(
        !m.env.providers[0]
            .calls()
            .iter()
            .any(|c| format!("{c:?}").contains("later please")),
        "nothing reached the provider"
    );
}

#[gpui::test]
async fn agent_send_rate_limited_is_queued_not_failed_and_sent_once(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    m.env.providers[0].fail_next(
        domain::test_support::Op::Send,
        domain::ProviderError::RateLimited,
    );
    let r = m
        .call(
            "send_message",
            json!({ "workspace": "fake/w1", "conversation": "D1", "text": "limited once" }),
        )
        .await;
    assert!(
        r.to_string().contains("queued"),
        "told it is queued, not failed: {r}"
    );
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .outbox()
                .is_empty()
        })
    });
    let sent = m.env.providers[0]
        .calls()
        .into_iter()
        .filter(|c| format!("{c:?}").contains("limited once"))
        .count();
    assert_eq!(sent, 1, "one provider send");
}

#[gpui::test]
async fn page_reads_store_then_provider_and_persists(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    let s = m.w.read_with(cx, |w, _| w.session(&key("w1")).unwrap());
    let before = m.env.providers[0].request_count();
    // The store may hold the seeded message already; ask for more than it has.
    let page = s
        .update(cx, |s, cx| s.page(cid("D1"), None, 30, true, cx))
        .await
        .unwrap();
    assert!(page.value.messages.iter().any(|x| &*x.text == "hi"));
    let again = s
        .update(cx, |s, cx| s.page(cid("D1"), None, 30, false, cx))
        .await
        .unwrap();
    assert_eq!(
        again.provider_calls, 0,
        "local only never calls the provider"
    );
    assert!(
        again.value.messages.iter().any(|x| &*x.text == "hi"),
        "persisted"
    );
    assert!(m.env.providers[0].request_count() >= before);
}

#[gpui::test]
async fn backend_never_blocks_main_thread(cx: &mut TestAppContext) {
    use domain::test_support::mid;
    let m = start(cx, &settings_json(true, ""));
    let main = std::thread::current().id();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let p = m.env.providers[1].clone();
    let c = conv("C9", "slow");
    p.add_conversation(c);
    p.add_member(member("u2", "Other"));
    let release_rx = std::sync::Mutex::new(release_rx);
    p.add_lazy_messages(&cid("C9"), move || {
        entered_tx.send(std::thread::current().id()).unwrap();
        let _ = release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(20));
        let _ = mid("C9", "1.000000");
        vec![msg("C9", "1.000000", "slow one")]
    });
    let backend = cx.update(|cx| Arc::new(AppBackend::new(Hop::start(cx))));
    let (b, ws, c9) = (backend.clone(), key("w2"), cid("C9"));
    let fut =
        m.rt.spawn(async move { b.messages(&ws, &c9, None, 10, true).await });
    let who =
        m.rt.spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
            .await
            .unwrap();
    assert_ne!(who.unwrap(), main, "the provider ran off the main thread");
    // While the provider is stuck, entities still update on the main thread.
    let s = m.w.read_with(cx, |w, _| w.session(&key("w1")).unwrap());
    s.update(cx, |s, cx| s.open(cid("D1"), cx));
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1")).unwrap().read(cx).selected() == Some(&cid("D1"))
        })
    });
    m.w.read_with(cx, |w, cx| {
        assert_eq!(
            w.session(&key("w1")).unwrap().read(cx).selected(),
            Some(&cid("D1"))
        );
    });
    release_tx.send(()).unwrap();
    let got = fut.await.unwrap().unwrap();
    assert_eq!(got.provider_calls, 1);
}

/// A page read for an agent lands away from what the store holds: the hole
/// is recorded, and paging on from it adds none of its own.
#[test]
fn page_away_from_stored_history_records_the_hole() {
    use domain::test_support::{FakeProvider, ts, uid};
    use domain::{Gap, PersistOp};
    use futures::executor::block_on;
    use parla::mcp_backend::SessionIo;
    use store::MemoryStore;

    let seq = |from: u32, to: u32| -> Vec<domain::Message> {
        (from..=to)
            .map(|n| msg("C1", &format!("{n}.000000"), "x"))
            .collect()
    };
    let p = FakeProvider::new("w1", uid("me"));
    p.add_conversation(conv("C1", "general"));
    for m in seq(1, 60) {
        p.add_message(m);
    }
    let io = SessionIo {
        workspace: key("w1"),
        provider: Arc::new(p),
        store: Arc::new(MemoryStore::default()),
    };
    block_on(io.store.apply(
        &io.workspace,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: seq(1, 3),
        },
    ))
    .unwrap();
    let gap = |a: &str, b: &str| Gap {
        conversation: cid("C1"),
        after: ts(a),
        before: ts(b),
    };
    let gaps = || block_on(io.store.gaps(&io.workspace, &cid("C1"))).unwrap();

    let first = block_on(io.page(&cid("C1"), None, 5, true)).unwrap();
    assert_eq!(first.provider_calls, 1);
    assert_eq!(gaps(), [gap("3.000000", "56.000000")]);

    block_on(io.page(&cid("C1"), Some(ts("56.000000")), 5, true)).unwrap();
    assert_eq!(gaps(), [gap("3.000000", "51.000000")]);
}

/// An agent's old page leaves the live end unknown. The next live post is
/// stored as a page too, and scrolling up fills the hole between them.
#[gpui::test]
async fn a_live_post_after_an_agent_page_records_and_fills_the_hole(cx: &mut TestAppContext) {
    use domain::test_support::{FakeProvider, ts, uid};
    use domain::{Gap, PersistOp};
    use futures::executor::block_on;
    use store::Store as _;

    let p = Arc::new(FakeProvider::new("w1", uid("u1")));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_message(msg("C1", "1.000000", "hi"));
    let e = support::env_with(cx, &settings_json(true, ""), vec![p.clone()]);
    let m = start_with(cx, e);
    for n in 2..=60 {
        p.add_message(msg("C1", &format!("{n}.000000"), "old"));
    }
    let (ws, c) = (key("w1"), cid("C1"));
    block_on(m.env.sqlite.apply(
        &ws,
        PersistOp::Messages {
            conversation: c.clone(),
            messages: vec![msg("C1", "1.000000", "hi")],
        },
    ))
    .unwrap();
    let backend = cx.update(|cx| Arc::new(AppBackend::new(Hop::start(cx))));
    let (b, w, conversation) = (backend, ws.clone(), c.clone());
    let page =
        m.rt.spawn(async move {
            b.messages(&w, &conversation, Some(ts("41.000000")), 5, true)
                .await
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page.provider_calls, 1);
    let gap = |a: &str, b: &str| Gap {
        conversation: c.clone(),
        after: ts(a),
        before: ts(b),
    };
    let gaps = || block_on(m.env.sqlite.gaps(&ws, &c)).unwrap();
    assert!(gaps().contains(&gap("1.000000", "36.000000")));

    for n in 61..=99 {
        p.add_message(msg("C1", &format!("{n}.000000"), "missed"));
    }
    let live = msg("C1", "100.000000", "live");
    p.add_message(live.clone());
    p.push(ProviderEvent::MessagePosted(live));
    settle_until(cx, |_| {
        block_on(m.env.sqlite.message(&ws, &c, &ts("100.000000")))
            .unwrap()
            .is_some()
    });
    let gaps_after_post = gaps();
    assert!(
        gaps_after_post.contains(&gap("40.000000", "100.000000")),
        "the live post records what the agent page did not reach: {gaps_after_post:?}"
    );

    let s = m.w.read_with(cx, |w, _| w.session(&ws).unwrap());
    s.update(cx, |s, cx| s.seed_from_store(c.clone(), cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&c)
                .is_some_and(|w| w.newest_ts() == Some(&ts("100.000000")))
        })
    });
    for _ in 0..4 {
        let crossed = s.read_with(cx, |s, _| {
            s.state().windows[&c]
                .messages()
                .first()
                .is_some_and(|m| m.id.ts <= ts("36.000000"))
        });
        if crossed {
            break;
        }
        s.update(cx, |s, cx| s.load_older(c.clone(), cx));
        settle(cx);
    }
    let rows = s.read_with(cx, |s, _| {
        s.state().windows[&c]
            .messages()
            .iter()
            .map(|m| m.id.ts.0.split('.').next().unwrap().parse::<u32>().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(rows, (36..=100).collect::<Vec<_>>(), "nothing skipped");
    assert!(!gaps().contains(&gap("40.000000", "100.000000")));
}

struct AgentRig {
    /// Holds the app directories for the length of the test.
    _env: support::Env,
    provider: Arc<domain::test_support::FakeProvider>,
    store: Arc<crate::reconnect_gap::GateStore>,
    backend: Arc<AppBackend>,
    rt: tokio::runtime::Runtime,
    ws: settings::WorkspaceKey,
    c: domain::ConversationId,
}

impl AgentRig {
    fn new(cx: &mut TestAppContext) -> Self {
        use domain::test_support::{FakeProvider, uid};
        use gpui::AppContext as _;
        use parla::workspaces::{Workspaces, WorkspacesHandle};

        let ws = key("w1");
        let c = cid("C1");
        let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
        provider.add_conversation(conv("C1", "general"));
        provider.add_member(member("u1", "Me"));
        for n in 1..=60 {
            provider.add_message(msg("C1", &format!("{n}.000000"), "old"));
        }
        let env = support::env_with(cx, &settings_json(true, ""), vec![provider.clone()]);
        // A session takes its store from this global when it is set: without
        // it the session writes through the gate store, as the backend does.
        cx.update(|cx| cx.remove_global::<parla::root_view::SqliteHandle>());
        let store = crate::reconnect_gap::GateStore::new();
        let st: Arc<dyn store::Store> = store.clone();
        let (registry, data, cache) = (env.registry.clone(), env.data.clone(), env.cache.clone());
        let w = cx.new(|cx| {
            let mut w = Workspaces::new(&registry, st, cx).with_dirs(data, cache);
            w.start_all(cx);
            w
        });
        cx.update(|cx| cx.set_global(WorkspacesHandle(w.clone())));
        settle_until(cx, |cx| {
            w.read_with(cx, |w, cx| {
                w.ready_to_lock(cx)
                    && w.sessions()
                        .all(|s| s.read(cx).sync_progress().directory.is_some())
            })
        });
        settle(cx);
        let backend = cx.update(|cx| Arc::new(AppBackend::new(Hop::start(cx))));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let r = Self {
            _env: env,
            provider,
            store,
            backend,
            rt,
            ws,
            c,
        };
        futures::executor::block_on(store::Store::apply(
            &*r.store,
            &r.ws,
            domain::PersistOp::Messages {
                conversation: r.c.clone(),
                messages: vec![msg("C1", "1.000000", "old")],
            },
        ))
        .unwrap();
        r.store.clear_writes();
        r
    }

    fn page_task(
        &self,
        before: Option<domain::MessageTs>,
        limit: u32,
    ) -> tokio::task::JoinHandle<
        Result<mcp::backend::Fetched<domain::HistoryPage>, mcp::backend::BackendError>,
    > {
        let (b, ws, c) = (self.backend.clone(), self.ws.clone(), self.c.clone());
        self.rt
            .spawn(async move { b.messages(&ws, &c, before, limit, true).await })
    }

    async fn page(&self, before: Option<domain::MessageTs>, limit: u32) {
        let _ = self.page_task(before, limit).await.unwrap();
    }

    fn add(&self, from: u32, to: u32) {
        for n in from..=to {
            self.provider
                .add_message(msg("C1", &format!("{n}.000000"), "missed"));
        }
    }

    fn post(&self, cx: &mut TestAppContext, n: u32) {
        let m = msg("C1", &format!("{n}.000000"), "live");
        self.provider.add_message(m.clone());
        self.provider.push(ProviderEvent::MessagePosted(m));
        let at = domain::test_support::ts(&format!("{n}.000000"));
        settle_until(cx, |_| {
            futures::executor::block_on(store::Store::message(&*self.store, &self.ws, &self.c, &at))
                .unwrap()
                .is_some()
        });
    }

    fn has_gap(&self, after: u32, before: u32) -> bool {
        let (after, before) = (
            domain::test_support::ts(&format!("{after}.000000")),
            domain::test_support::ts(&format!("{before}.000000")),
        );
        futures::executor::block_on(store::Store::gaps(&*self.store, &self.ws, &self.c))
            .unwrap()
            .iter()
            .any(|g| g.after == after && g.before == before)
    }

    fn assert_post_write(&self, n: u32, page: bool) {
        use domain::PersistOp;

        let at = domain::test_support::ts(&format!("{n}.000000"));
        let writes = self.store.writes();
        let has = |m: &domain::Message| m.id.ts == at;
        let plain = writes.iter().any(
            |op| matches!(op, PersistOp::Messages { messages, .. } if messages.iter().any(has)),
        );
        let paged = writes
            .iter()
            .any(|op| matches!(op, PersistOp::Page { messages, .. } if messages.iter().any(has)));
        assert_eq!(
            (plain, paged),
            (!page, page),
            "message {n} write: {writes:?}"
        );
    }
}

/// Continuing from the cursor of the page just stored adds no open top: the
/// next live post remains one plain write and records no false gap.
#[gpui::test]
async fn ordinary_agent_pages_do_not_mark_the_next_live_post(cx: &mut TestAppContext) {
    use domain::test_support::ts;

    let r = AgentRig::new(cx);
    r.page(None, 5).await;
    r.page(Some(ts("56.000000")), 5).await;
    r.store.clear_writes();
    r.post(cx, 61);
    assert!(!r.has_gap(60, 61));
    r.assert_post_write(61, false);
}

/// The detached page's marker is already set when its store write answers.
/// A post reduced while that answer is paused consumes it; no late marker
/// makes the following post open a false gap.
#[gpui::test]
async fn a_live_post_between_an_agent_write_and_its_answer_uses_the_early_marker(
    cx: &mut TestAppContext,
) {
    use domain::test_support::ts;

    let r = AgentRig::new(cx);
    let (entered, release) = r.store.pause_after_next_page();
    let page = r.page_task(Some(ts("41.000000")), 5);
    r.rt.spawn_blocking(move || entered.recv_timeout(Duration::from_secs(20)))
        .await
        .unwrap()
        .unwrap();
    r.add(61, 99);
    r.store.clear_writes();
    r.post(cx, 100);
    release.send(()).unwrap();
    page.await.unwrap().unwrap();
    r.post(cx, 101);

    assert!(r.has_gap(40, 100));
    assert!(!r.has_gap(100, 101));
    r.assert_post_write(100, true);
    r.assert_post_write(101, false);
}

/// A second agent read landing during the first one's store write is not a
/// live post: the marker stays and the next post records the hole.
#[gpui::test]
async fn a_second_agent_page_during_a_write_keeps_the_top_marker(cx: &mut TestAppContext) {
    use domain::test_support::ts;

    let r = AgentRig::new(cx);
    let (entered, release) = r.store.pause_after_next_page();
    let first = r.page_task(Some(ts("41.000000")), 5);
    r.rt.spawn_blocking(move || entered.recv_timeout(Duration::from_secs(20)))
        .await
        .unwrap()
        .unwrap();
    r.page(Some(ts("51.000000")), 20).await;
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    r.add(61, 99);
    r.store.clear_writes();
    r.post(cx, 100);

    assert!(r.has_gap(50, 100), "the hole above the second page is owed");
    r.assert_post_write(100, true);
}

/// A failed newest write cannot clear an owed marker; a failed detached write
/// cannot leave a new one behind. The next posts show which marker survived.
#[gpui::test]
async fn failed_agent_page_writes_leave_the_top_marker_as_it_was(cx: &mut TestAppContext) {
    use domain::test_support::ts;
    use store::WriteFault;

    let r = AgentRig::new(cx);
    r.page(Some(ts("41.000000")), 5).await;
    r.store.set_write_fault(WriteFault::Fail);
    r.page(None, 10).await;
    r.store.set_write_fault(WriteFault::None);
    r.add(61, 99);
    r.store.clear_writes();
    r.post(cx, 100);
    assert!(r.has_gap(40, 100));
    r.assert_post_write(100, true);

    r.add(101, 120);
    r.store.set_write_fault(WriteFault::Fail);
    r.page(Some(ts("121.000000")), 10).await;
    r.store.set_write_fault(WriteFault::None);
    r.store.clear_writes();
    r.post(cx, 121);
    assert!(!r.has_gap(100, 121));
    r.assert_post_write(121, false);
}

/// A thread with more replies than the cache holds must not read as
/// complete: 60 of 300 replies cached, a page of 50 says more follow, and the
/// cursor path serves the next replies.
#[test]
fn thread_page_from_a_partial_cache_reports_more_and_pages_on() {
    use domain::PersistOp;
    use domain::test_support::{FakeProvider, ts, uid};
    use futures::executor::block_on;
    use parla::mcp_backend::SessionIo;
    use store::MemoryStore;

    let reply = |n: u32| {
        let mut m = msg("C1", &format!("{}.000000", n + 1), "r");
        m.thread_root = Some(ts("1.000000"));
        m
    };
    let mut root = msg("C1", "1.000000", "root");
    root.reply_count = 300;
    let p = FakeProvider::new("w1", uid("me"));
    p.add_conversation(conv("C1", "general"));
    p.add_message(root.clone());
    for n in 1..=300 {
        p.add_message(reply(n));
    }
    let io = SessionIo {
        workspace: key("w1"),
        provider: Arc::new(p),
        store: Arc::new(MemoryStore::default()),
    };
    let mut cached = vec![root];
    cached.extend((1..60).map(reply));
    block_on(io.store.apply(
        &io.workspace,
        PersistOp::Messages {
            conversation: cid("C1"),
            messages: cached,
        },
    ))
    .unwrap();

    let first = block_on(io.thread_page(&cid("C1"), &ts("1.000000"), None, 50, true)).unwrap();
    assert_eq!(first.value.messages.len(), 50);
    assert!(first.value.has_more, "250 replies are still unread");
    let last = first.value.messages.last().unwrap().id.ts.clone();
    let next = block_on(io.thread_page(&cid("C1"), &ts("1.000000"), Some(last.clone()), 50, true))
        .unwrap();
    assert_eq!(next.value.messages.len(), 50);
    assert!(next.value.messages[0].id.ts > last);
}

// Sends with an idempotency key: the session's ledger answers a replay from
// the send already made (never a second post), whether or not anyone waited.

use std::cell::RefCell;
use std::rc::Rc;

use components::TimelineSource;
use domain::test_support::{Op, mid};
use domain::{ClientMsgId, Message, MessageTs, ProviderError};
use gpui::Entity;
use mcp::backend::{BackendError, SendRequest};
use parla::send_ledger::{Answer, Keyed, Lookup, Request, SETTLED_HARD, SendError, SendLedger};
use parla::session::{StoreHealth, WorkspaceSession};
use store_sqlite::{DbId, Key, KeySource, MemoryKeySource, SqliteConfig, SqliteStore};

type Slot = Rc<RefCell<Option<Answer>>>;
type SendCall = tokio::task::JoinHandle<Result<Message, BackendError>>;

fn send_req(client: &str, text: &str, key: &str) -> SendRequest {
    SendRequest {
        client: Arc::from(client),
        conversation: cid("D1"),
        thread: None,
        broadcast: false,
        text: Arc::from(text),
        idempotency_key: Some(Arc::from(key)),
        known_only: false,
    }
}

fn spawn_send(m: &support::mcp_env::Mcp, b: &Arc<AppBackend>, req: SendRequest) -> SendCall {
    let b = b.clone();
    m.rt.spawn(async move { b.send(&key("w1"), req).await })
}

fn finish(
    m: &support::mcp_env::Mcp,
    cx: &mut TestAppContext,
    h: SendCall,
) -> Result<Message, BackendError> {
    settle_until(cx, |_| h.is_finished());
    m.rt.block_on(h).unwrap()
}

fn sends_of(m: &support::mcp_env::Mcp, text: &str) -> usize {
    m.env.providers[0]
        .calls()
        .iter()
        .filter(|c| format!("{c:?}").contains(text))
        .count()
}

fn outbox_ids(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) -> Vec<ClientMsgId> {
    m.w.read_with(cx, |w, cx| {
        let s = w.session(&key("w1")).unwrap();
        let ids = s.read(cx).state().outbox().iter().map(|i| i.id.clone());
        ids.collect()
    })
}

/// Provider requests made since `before` (failed attempts count).
fn requests_since(m: &support::mcp_env::Mcp, before: u64) -> u64 {
    m.env.providers[0].request_count() - before
}

/// No send call is on its way any more (its result, late or not, is in).
fn nothing_in_flight(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) {
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .outbox_inflight()
                .is_empty()
        })
    });
}

fn row_failed(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) {
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .outbox()
                .iter()
                .any(|i| matches!(i.state, domain::OutboxState::Failed(_)))
        })
    });
}

fn outbox_drained(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) {
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .outbox()
                .is_empty()
        })
    });
}

fn go_offline(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) {
    m.env.providers[0].push(ProviderEvent::Disconnected);
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, cx| {
            w.session(&key("w1")).unwrap().read(cx).state().connection
                == domain::Connection::Offline
        })
    });
}

fn backend(cx: &mut TestAppContext) -> Arc<AppBackend> {
    cx.update(|cx| Arc::new(AppBackend::new(Hop::start(cx))))
}

fn session(m: &support::mcp_env::Mcp, cx: &mut TestAppContext) -> Entity<WorkspaceSession> {
    m.w.read_with(cx, |w, _| w.session(&key("w1")).unwrap())
}

/// A keyed call marked `known_only`, as the MCP tool makes it after skipping
/// the user's confirmation for a key the ledger knew.
fn call_known_only(s: &Entity<WorkspaceSession>, cx: &mut TestAppContext, key: &str) -> Slot {
    let slot = Slot::default();
    let out = slot.clone();
    let keyed = Keyed {
        key: (Arc::<str>::from("agent"), Arc::<str>::from(key)),
        known_only: true,
    };
    cx.update(|cx| {
        let t = s.update(cx, |s, cx| {
            s.send_and_wait(cid("D1"), None, false, "x".to_string(), Some(keyed), cx)
        });
        cx.spawn(async move |_| {
            *out.borrow_mut() = Some(t.await);
        })
        .detach();
    });
    slot
}

/// One keyed `send_and_wait` call, made synchronously on the main thread so a
/// test knows the call is registered before it goes on.
fn call_in(
    s: &Entity<WorkspaceSession>,
    cx: &mut TestAppContext,
    text: &str,
    thread: Option<MessageTs>,
    broadcast: bool,
    key: Option<&str>,
) -> Slot {
    let slot = Slot::default();
    let out = slot.clone();
    let key = key.map(|k| Keyed {
        key: (Arc::<str>::from("agent"), Arc::<str>::from(k)),
        known_only: false,
    });
    cx.update(|cx| {
        let t = s.update(cx, |s, cx| {
            s.send_and_wait(cid("D1"), thread, broadcast, text.to_string(), key, cx)
        });
        cx.spawn(async move |_| {
            *out.borrow_mut() = Some(t.await);
        })
        .detach();
    });
    slot
}

fn call(s: &Entity<WorkspaceSession>, cx: &mut TestAppContext, text: &str, key: &str) -> Slot {
    call_in(s, cx, text, None, false, Some(key))
}

fn answer(cx: &mut TestAppContext, slot: &Slot) -> Answer {
    settle_until(cx, |_| slot.borrow().is_some());
    slot.borrow_mut().take().unwrap()
}

fn unanswered(cx: &mut TestAppContext, slot: &Slot) -> bool {
    cx.run_until_parked();
    slot.borrow().is_none()
}

/// The signed-in user's post of `text`, as the provider's echo.
fn echo(m: &support::mcp_env::Mcp, cx: &mut TestAppContext, text: &str) -> Message {
    let mut e = msg("D1", "9.000001", text);
    e.author = m.w.read_with(cx, |w, cx| {
        w.session(&key("w1"))
            .unwrap()
            .read(cx)
            .state()
            .self_user
            .clone()
    });
    e
}

#[gpui::test]
async fn a_send_delivered_after_reconnect_answers_its_replay(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    go_offline(&m, cx);
    let first = call(&s, cx, "queued offline", "k1");
    let r = answer(cx, &first);
    assert_eq!(r.err(), Some(SendError::Queued { offline: true }));
    assert_eq!(sends_of(&m, "queued offline"), 0, "nothing sent offline");
    // Nobody waits any more when it reconnects and goes out.
    m.env.providers[0].push(ProviderEvent::Connected { reconnect: true });
    outbox_drained(&m, cx);
    assert_eq!(sends_of(&m, "queued offline"), 1);
    let again = call(&s, cx, "queued offline", "k1");
    assert!(answer(cx, &again).is_ok(), "the delivered message");
    assert_eq!(sends_of(&m, "queued offline"), 1, "never sent twice");
}

#[gpui::test]
async fn a_user_retry_settles_the_ledger_and_the_replay_gets_the_message(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let before = m.env.providers[0].request_count();
    m.env.providers[0].fail_next(Op::Send, ProviderError::Other("boom".into()));
    let first = call(&s, cx, "retry me", "k1");
    // The first failure already says the message may have been delivered.
    assert_eq!(
        answer(cx, &first).err(),
        Some(SendError::EarlierFailed { maybe_sent: true })
    );
    let again = call(&s, cx, "retry me", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::EarlierFailed { maybe_sent: true })
    );
    let id = outbox_ids(&m, cx).remove(0);
    s.update(cx, |s, cx| TimelineSource::retry_send(s, id, cx));
    outbox_drained(&m, cx);
    let replay = call(&s, cx, "retry me", "k1");
    assert!(answer(cx, &replay).is_ok(), "delivered by the user's retry");
    assert_eq!(sends_of(&m, "retry me"), 1, "one send, the user's");
    assert_eq!(
        requests_since(&m, before),
        2,
        "the failed try and the retry"
    );
}

#[gpui::test]
async fn a_refused_send_says_nothing_was_sent_on_replay(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let before = m.env.providers[0].request_count();
    m.env.providers[0].fail_next(Op::Send, ProviderError::NotAllowed("no".into()));
    let first = call(&s, cx, "refused", "k1");
    assert!(matches!(answer(cx, &first), Err(SendError::Provider(_))));
    let again = call(&s, cx, "refused", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::EarlierFailed { maybe_sent: false })
    );
    assert_eq!(
        requests_since(&m, before),
        1,
        "the replay never reached the provider"
    );
}

#[gpui::test]
async fn discarding_an_in_flight_send_answers_and_a_release_sends_once(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    m.env.providers[0].hold(Op::Send);
    let slot = call(&s, cx, "never mind", "k1");
    let id = outbox_ids(&m, cx).remove(0);
    s.update(cx, |s, cx| TimelineSource::discard_send(s, id, cx));
    assert_eq!(
        answer(cx, &slot).err(),
        Some(SendError::Discarded { maybe_sent: true })
    );
    let again = call(&s, cx, "never mind", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::Discarded { maybe_sent: true })
    );
    let before = m.env.providers[0].request_count();
    m.env.providers[0].release();
    // The late HTTP result arrives after the discard.
    nothing_in_flight(&m, cx);
    let late = call(&s, cx, "never mind", "k1");
    assert_eq!(
        answer(cx, &late).err(),
        Some(SendError::Discarded { maybe_sent: true }),
        "a late result does not undo the discard"
    );
    assert_eq!(sends_of(&m, "never mind"), 1, "the in-flight send only");
    assert_eq!(requests_since(&m, before), 0, "no further attempt");
}

#[gpui::test]
async fn discarding_a_requeued_send_says_it_may_have_been_sent(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    m.env.providers[0].fail_next(Op::Send, ProviderError::Network("reset".into()));
    let first = call(&s, cx, "went back", "k1");
    // Online, the error is a requeue, not an offline workspace.
    assert_eq!(
        answer(cx, &first).err(),
        Some(SendError::Queued { offline: false })
    );
    let id = outbox_ids(&m, cx).remove(0);
    s.update(cx, |s, cx| TimelineSource::discard_send(s, id, cx));
    cx.run_until_parked();
    let again = call(&s, cx, "went back", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::Discarded { maybe_sent: true })
    );
}

#[gpui::test]
async fn concurrent_calls_with_one_key_share_one_send(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    m.env.providers[0].hold(Op::Send);
    let (a, b) = (
        call(&s, cx, "once only", "k2"),
        call(&s, cx, "once only", "k2"),
    );
    m.env.providers[0].release();
    let (ra, rb) = (answer(cx, &a), answer(cx, &b));
    assert!(ra.is_ok() && rb.is_ok(), "{ra:?} {rb:?}");
    assert_eq!(sends_of(&m, "once only"), 1, "one provider send");
}

#[gpui::test]
async fn a_key_reused_for_a_different_request_is_an_error(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    m.env.providers[0].hold(Op::Send);
    let first = call(&s, cx, "first text", "k4");
    let other_text = call(&s, cx, "other text", "k4");
    let broadcast = call_in(&s, cx, "first text", None, true, Some("k4"));
    let thread = call_in(
        &s,
        cx,
        "first text",
        Some(mid("D1", "1.0").ts),
        false,
        Some("k4"),
    );
    for slot in [&other_text, &broadcast, &thread] {
        assert_eq!(answer(cx, slot).err(), Some(SendError::KeyReused));
    }
    m.env.providers[0].release();
    assert!(answer(cx, &first).is_ok());
    assert_eq!(sends_of(&m, "other text"), 0);
}

#[gpui::test]
async fn an_echo_without_a_client_id_settles_before_a_later_http_error(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.hold(Op::Send);
    p.fail_next(Op::Send, ProviderError::Other("late error".into()));
    let slot = call(&s, cx, "echoed first", "k7");
    p.push(ProviderEvent::MessagePosted(echo(&m, cx, "echoed first")));
    let r = answer(cx, &slot);
    assert!(r.is_ok(), "told it was delivered: {r:?}");
    p.release();
    // The late HTTP error arrives after the echo settled the send.
    nothing_in_flight(&m, cx);
    let again = call(&s, cx, "echoed first", "k7");
    assert!(answer(cx, &again).is_ok(), "the replay is still delivered");
}

#[gpui::test]
async fn a_replay_returns_the_first_message_even_when_the_server_rewrote_the_text(
    cx: &mut TestAppContext,
) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.hold(Op::Send);
    let slot = call(&s, cx, "as typed", "k8");
    let mut e = echo(&m, cx, "as the server stored it");
    e.client_msg_id = outbox_ids(&m, cx).first().cloned();
    p.push(ProviderEvent::MessagePosted(e));
    let first = answer(cx, &slot).expect("delivered");
    p.release();
    cx.run_until_parked();
    let again = call(&s, cx, "as typed", "k8");
    let second = answer(cx, &again).expect("replayed, not KEY_REUSED");
    assert_eq!(second.id, first.id);
    assert_eq!(&*second.text, "as the server stored it");
}

#[gpui::test]
async fn going_offline_answers_queued_callers_and_keeps_the_sending_one(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.hold(Op::Send);
    // The outbox sends at most MAX_IN_FLIGHT at once: fill it, then queue one.
    let sending: Vec<Slot> = (0..domain::MAX_IN_FLIGHT)
        .map(|i| call(&s, cx, &format!("in flight {i}"), &format!("f{i}")))
        .collect();
    let queued = call(&s, cx, "behind them", "q1");
    assert!(unanswered(cx, &queued), "not started, still waiting");
    go_offline(&m, cx);
    assert_eq!(
        answer(cx, &queued).err(),
        Some(SendError::Queued { offline: true })
    );
    for slot in &sending {
        assert!(unanswered(cx, slot), "its answer is still on its way");
    }
    p.release();
    for slot in &sending {
        assert!(answer(cx, slot).is_ok());
    }
}

#[gpui::test]
async fn a_replay_while_offline_joins_the_send_in_flight(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.hold(Op::Send);
    let first = call(&s, cx, "on its way", "k1");
    go_offline(&m, cx);
    let replay = call(&s, cx, "on its way", "k1");
    assert!(unanswered(cx, &replay), "joined, not queued or enqueued");
    p.release();
    assert!(answer(cx, &first).is_ok());
    assert!(answer(cx, &replay).is_ok());
    assert_eq!(sends_of(&m, "on its way"), 1);
}

#[gpui::test]
async fn discarding_a_failed_send_then_replaying_says_discarded(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    m.env.providers[0].fail_next(Op::Send, ProviderError::Other("boom".into()));
    let first = call(&s, cx, "dropped later", "k1");
    assert!(answer(cx, &first).is_err());
    let id = outbox_ids(&m, cx).remove(0);
    s.update(cx, |s, cx| TimelineSource::discard_send(s, id, cx));
    cx.run_until_parked();
    let again = call(&s, cx, "dropped later", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::Discarded { maybe_sent: true })
    );
    assert_eq!(sends_of(&m, "dropped later"), 0, "never reposted");
}

#[gpui::test]
async fn a_requeue_then_a_refusal_stays_maybe_sent(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.fail_next(Op::Send, ProviderError::Network("reset".into()));
    p.fail_next(Op::Send, ProviderError::NotAllowed("no".into()));
    let first = call(&s, cx, "twice told", "k1");
    assert_eq!(
        answer(cx, &first).err(),
        Some(SendError::Queued { offline: false })
    );
    // A reconnect sends the queued item again; the provider now refuses it.
    go_offline(&m, cx);
    p.push(ProviderEvent::Connected { reconnect: true });
    row_failed(&m, cx);
    let again = call(&s, cx, "twice told", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::EarlierFailed { maybe_sent: true }),
        "the first try may have got through"
    );
    assert_eq!(sends_of(&m, "twice told"), 0);
}

#[gpui::test]
async fn a_failure_then_retry_then_a_refusal_stays_maybe_sent(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.fail_next(Op::Send, ProviderError::Other("boom".into()));
    let first = call(&s, cx, "retried", "k1");
    assert!(answer(cx, &first).is_err());
    let before = p.request_count();
    p.fail_next(Op::Send, ProviderError::NotAllowed("no".into()));
    let id = outbox_ids(&m, cx).remove(0);
    s.update(cx, |s, cx| TimelineSource::retry_send(s, id, cx));
    settle_until(cx, |_| p.request_count() > before);
    row_failed(&m, cx);
    cx.run_until_parked();
    let again = call(&s, cx, "retried", "k1");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::EarlierFailed { maybe_sent: true }),
        "a refusal of the retry does not clear the doubt"
    );
}

#[gpui::test]
async fn a_session_replaced_while_a_send_is_queued_posts_it_once(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    go_offline(&m, cx);
    let first = call(&s, cx, "across sessions", "k1");
    assert_eq!(
        answer(cx, &first).err(),
        Some(SendError::Queued { offline: true })
    );
    let old = s.entity_id();
    m.w.update(cx, |w, cx| w.adopt(key("w1"), cx));
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, _| {
            w.session(&key("w1")).is_some_and(|n| n.entity_id() != old)
        })
    });
    let s2 = session(&m, cx);
    m.env.providers[0].push(ProviderEvent::Connected { reconnect: true });
    settle_until(cx, |_| sends_of(&m, "across sessions") >= 1);
    // The new session knows the key: a replay joins or answers, never reposts.
    let again = call(&s2, cx, "across sessions", "k1");
    assert!(answer(cx, &again).is_ok(), "the one delivered message");
    cx.run_until_parked();
    assert_eq!(sends_of(&m, "across sessions"), 1, "posted once");
}

#[gpui::test]
async fn one_key_in_two_workspaces_is_refused_in_both_layers(cx: &mut TestAppContext) {
    let settings = r#"{ "mcp": { "enabled": true, "workspaces": {
        "fake/w1": { "enabled": true, "allow_writes": true, "confirm_writes": false, "include_dms": true },
        "fake/w2": { "enabled": true, "allow_writes": true, "confirm_writes": false, "include_dms": true } } } }"#;
    let m = start(cx, settings);
    let b = backend(cx);
    // The app's ledger (a replay through the backend directly).
    let h1 = spawn_send(&m, &b, send_req("agent", "two places", "kk"));
    assert!(finish(&m, cx, h1).is_ok());
    let b2 = b.clone();
    let other = m.rt.spawn(async move {
        b2.send(&key("w2"), send_req("agent", "two places", "kk"))
            .await
    });
    settle_until(cx, |_| other.is_finished());
    assert!(matches!(
        m.rt.block_on(other).unwrap(),
        Err(BackendError::KeyReused)
    ));
    assert!(
        m.env.providers[1].calls().is_empty(),
        "nothing posted in w2"
    );
    // The tool layer over IPC: the same key for the other workspace is refused
    // too, and a repeat in the first one posts nothing more.
    let args = |ws: &str, text: &str| json!({ "workspace": ws, "conversation": "D1", "text": text, "idempotency_key": "tool-key" });
    let a = m.call("send_message", args("fake/w1", "via tool")).await;
    assert!(a.get("error").is_none(), "{a}");
    let again = m.call("send_message", args("fake/w1", "via tool")).await;
    assert_eq!(a["ts"], again["ts"], "the repeat is the first message");
    let wrong = m.call("send_message", args("fake/w2", "via tool")).await;
    assert!(wrong.get("error").is_some(), "{wrong}");
    assert_eq!(sends_of(&m, "via tool"), 1, "posted once in total");
}

#[gpui::test]
async fn a_replay_of_a_known_key_does_not_prompt_even_when_confirmation_is_on(
    cx: &mut TestAppContext,
) {
    // Confirmation is on and nobody answers: only a send that reached the
    // ledger can answer without the user.
    let settings = r#"{ "mcp": { "enabled": true, "workspaces": {
        "fake/w1": { "enabled": true, "allow_writes": true, "confirm_writes": true, "include_dms": true } } } }"#;
    let m = start(cx, settings);
    let b = backend(cx);
    // Sent before (as an approved send would be): known to the app.
    let h = spawn_send(&m, &b, send_req("agent", "approved once", "kc"));
    assert!(finish(&m, cx, h).is_ok());
    let b2 = b.clone();
    let known = m.rt.spawn(async move {
        b2.send_known(&key("w1"), &send_req("agent", "approved once", "kc"))
            .await
    });
    settle_until(cx, |_| known.is_finished());
    assert!(m.rt.block_on(known).unwrap(), "known keys skip the prompt");
    let b3 = b.clone();
    let unknown = m.rt.spawn(async move {
        b3.send_known(&key("w1"), &send_req("agent", "approved once", "other"))
            .await
    });
    settle_until(cx, |_| unknown.is_finished());
    assert!(!m.rt.block_on(unknown).unwrap(), "an unknown key prompts");
}

#[gpui::test]
async fn two_clients_with_one_key_both_send(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let b = backend(cx);
    let h1 = spawn_send(&m, &b, send_req("agent-a", "same words", "k5"));
    assert!(finish(&m, cx, h1).is_ok());
    let h2 = spawn_send(&m, &b, send_req("agent-b", "same words", "k5"));
    assert!(finish(&m, cx, h2).is_ok());
    assert_eq!(sends_of(&m, "same words"), 2, "each client's send went out");
    let h3 = spawn_send(&m, &b, send_req("agent-a", "same words", "k5"));
    assert!(finish(&m, cx, h3).is_ok());
    assert_eq!(sends_of(&m, "same words"), 2, "a replay is not a send");
}

#[test]
fn the_ledger_keeps_settled_sends_until_the_hard_cap_and_never_a_pending_one() {
    let key = |i: usize| (Arc::<str>::from("agent"), Arc::<str>::from(format!("k{i}")));
    let request = |i: usize| Request {
        workspace: support::key("w1"),
        conversation: cid("D1"),
        thread: None,
        broadcast: false,
        text: Arc::from(format!("text {i}")),
    };
    let l = SendLedger::default();
    let pending = ClientMsgId(Arc::from("pending"));
    l.begin(pending.clone(), Some(key(99_999)), request(99_999));
    let failed = ClientMsgId(Arc::from("failed"));
    l.begin(failed.clone(), Some(key(99_998)), request(99_998));
    l.failed(&failed, &ProviderError::Other("x".into()));
    // 64 and more settled sends are all kept while young and under the cap.
    for i in 0..SETTLED_HARD + 5 {
        let id = ClientMsgId(Arc::from(format!("id{i}")));
        l.begin(id.clone(), Some(key(i)), request(i));
        l.delivered(&id, &msg("D1", "1.000001", "t"));
    }
    assert!(matches!(l.lookup(&key(0), &request(0)), Lookup::New));
    assert!(matches!(l.lookup(&key(4), &request(4)), Lookup::New));
    assert!(matches!(
        l.lookup(&key(5), &request(5)),
        Lookup::Answer(Ok(_))
    ));
    assert!(matches!(
        l.lookup(&key(SETTLED_HARD), &request(SETTLED_HARD)),
        Lookup::Answer(Ok(_))
    ));
    assert!(matches!(
        l.lookup(&key(99_999), &request(99_999)),
        Lookup::Pending(_)
    ));
    assert!(matches!(
        l.lookup(&key(99_998), &request(99_998)),
        Lookup::Answer(Err(SendError::EarlierFailed { maybe_sent: true }))
    ));
}

#[gpui::test]
async fn a_known_only_send_of_a_forgotten_key_enqueues_nothing(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let slot = call_known_only(&s, cx, "never-seen");
    assert_eq!(answer(cx, &slot).err(), Some(SendError::Forgotten));
    assert!(outbox_ids(&m, cx).is_empty(), "nothing was enqueued");
    assert_eq!(sends_of(&m, "x"), 0, "nothing reached the provider");
    // A key the ledger does hold is still answered or joined.
    let first = call(&s, cx, "x", "held");
    assert!(answer(cx, &first).is_ok());
    let again = call_known_only(&s, cx, "held");
    assert!(answer(cx, &again).is_ok());
    assert_eq!(sends_of(&m, "x"), 1);
}

#[gpui::test]
async fn a_replay_never_joins_a_send_before_the_outbox_has_loaded(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    // A session whose outbox has not loaded yet: a fresh ledger attaches it.
    let ledger = SendLedger::default();
    cx.update(|cx| s.update(cx, |s, _| s.set_send_ledger(ledger.clone())));
    assert!(!ledger.is_loaded(&key("w1")));
    m.env.providers[0].hold(Op::Send);
    let first = call(&s, cx, "before load", "kl");
    cx.run_until_parked();
    // The row would be joinable (in flight), but the ledger cannot vouch for
    // the outbox yet: the replay is told it is queued and enqueues nothing.
    let again = call(&s, cx, "before load", "kl");
    assert_eq!(
        answer(cx, &again).err(),
        Some(SendError::Queued { offline: false })
    );
    assert!(unanswered(cx, &first), "the first call still waits");
    m.env.providers[0].release();
    assert!(answer(cx, &first).is_ok());
    assert_eq!(sends_of(&m, "before load"), 1);
}

/// A key source that refuses on demand: the cache of a session opening then
/// fails and the session runs on the memory stand-in.
#[derive(Default)]
struct FlakyKeys {
    inner: MemoryKeySource,
    fail: std::sync::atomic::AtomicBool,
}

impl KeySource for FlakyKeys {
    fn get_or_create(
        &self,
        ws: &DbId,
    ) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(async { Err(store::StoreError::Other("keychain: denied".into())) });
        }
        self.inner.get_or_create(ws)
    }
    fn replace(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        self.inner.replace(ws)
    }
    fn delete(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<(), store::StoreError>> {
        self.inner.delete(ws)
    }
}

#[gpui::test]
async fn a_replay_after_a_stand_in_outbox_load_gets_the_delivered_message(cx: &mut TestAppContext) {
    let mut e = support::env(cx, &settings_json(true, ""));
    // The same data dir, opened through a key source that can refuse.
    let keys = Arc::new(FlakyKeys::default());
    e.sqlite.shutdown();
    e.sqlite = SqliteStore::start(
        SqliteConfig {
            dir: e.data.join("store"),
            cache_mb: 8,
        },
        keys.clone(),
    );
    let db = e.sqlite.clone();
    cx.update(|cx| cx.set_global(parla::root_view::SqliteHandle(db)));
    let m = start_with(cx, e);
    open_d1(&m, cx);
    let s = session(&m, cx);
    go_offline(&m, cx);
    let first = call(&s, cx, "stand in", "k1");
    assert_eq!(
        answer(cx, &first).err(),
        Some(SendError::Queued { offline: true })
    );
    // The session is replaced while the cache cannot open: the new one runs
    // on the memory stand-in and its outbox load there is empty.
    m.rt.block_on(m.env.sqlite.close(&key("w1"))).unwrap();
    keys.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let old = s.entity_id();
    m.w.update(cx, |w, cx| w.adopt(key("w1"), cx));
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, _| {
            w.session(&key("w1")).is_some_and(|n| n.entity_id() != old)
        })
    });
    // The test's own handle would keep the replaced session (and its queued
    // row) alive to send it again; the app drops it.
    drop(s);
    let s2 = session(&m, cx);
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    // The cache opens later and the real outbox loads: the queued row is back.
    keys.fail.store(false, std::sync::atomic::Ordering::SeqCst);
    s2.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| !s.state().outbox().is_empty())
    });
    m.env.providers[0].push(ProviderEvent::Connected { reconnect: true });
    settle_until(cx, |_| sends_of(&m, "stand in") >= 1);
    nothing_in_flight(&m, cx);
    let again = call(&s2, cx, "stand in", "k1");
    assert!(answer(cx, &again).is_ok(), "the delivered message");
    assert_eq!(sends_of(&m, "stand in"), 1, "posted once");
}

#[gpui::test]
async fn an_old_sessions_late_success_is_settled_by_the_echo(cx: &mut TestAppContext) {
    let m = start(cx, &settings_json(true, ""));
    open_d1(&m, cx);
    let s = session(&m, cx);
    let p = &m.env.providers[0];
    p.hold(Op::Send);
    let _first = call(&s, cx, "late success", "k1");
    cx.run_until_parked();
    let id = outbox_ids(&m, cx).remove(0);
    let old = s.entity_id();
    m.w.update(cx, |w, cx| w.adopt(key("w1"), cx));
    settle_until(cx, |cx| {
        m.w.read_with(cx, |w, _| {
            w.session(&key("w1")).is_some_and(|n| n.entity_id() != old)
        })
    });
    let s2 = session(&m, cx);
    // The new session found the row in flight: failed, may have been sent.
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| {
            s.state().outbox().iter().any(|i| {
                matches!(&i.state, domain::OutboxState::Failed(r) if r == domain::RESTART_REASON)
            })
        })
    });
    // The old session's own result never reaches it; the echo does.
    let mut e = echo(&m, cx, "late success");
    e.client_msg_id = Some(id);
    p.push(ProviderEvent::MessagePosted(e));
    outbox_drained(&m, cx);
    let again = call(&s2, cx, "late success", "k1");
    assert!(answer(cx, &again).is_ok(), "the delivered message");
    p.release();
    cx.run_until_parked();
    assert_eq!(sends_of(&m, "late success"), 1, "posted once");
}
