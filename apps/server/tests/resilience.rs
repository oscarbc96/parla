//! Ordering property tests and fault tests (spec section 14).
//!
//! The property tests drive a real server over HTTP and sockets with random
//! interleavings and check the invariants of P§6.3, P§10.2 and P§10.3. The
//! fault tests break one thing at a time: a cut socket, a slow consumer, a
//! restart, a failing write transaction, a missing blob, a corrupt upload, a
//! clock that goes backwards, a busy database.

use test_support as common;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::http::{Opts, TestServer};
use parla_server::store::ManualClock;
use parla_server::{AppState, Config};
use proptest::prelude::*;
use serde_json::{Value, json};
use server_conformance::ctx::{Ctx, Got, Sock, ts_of};
use server_conformance::{Fail, Settings};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

fn tokens() -> Vec<String> {
    ["alice", "bob", "carol"]
        .iter()
        .map(|h| format!("tok-{h}"))
        .collect()
}

async fn ctx_of(base: &str) -> Ctx {
    Ctx::init(&Settings::new(base, tokens()))
        .await
        .expect("ctx")
}

fn fail(e: Fail) -> String {
    format!("{e:?}")
}

// ============================================================ properties

#[derive(Clone, Debug)]
enum Op {
    Post {
        u: usize,
        c: usize,
        retry: bool,
    },
    Edit {
        u: usize,
        m: usize,
    },
    Delete {
        u: usize,
        m: usize,
    },
    React {
        u: usize,
        m: usize,
        e: usize,
        add: bool,
    },
    Join {
        u: usize,
        c: usize,
    },
    Leave {
        u: usize,
        c: usize,
    },
    Connect {
        u: usize,
    },
    Disconnect {
        u: usize,
    },
    Resume {
        u: usize,
    },
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        8 => (0..3usize, 0..3usize, any::<bool>()).prop_map(|(u, c, retry)| Op::Post { u, c, retry }),
        2 => (0..3usize, 0..64usize).prop_map(|(u, m)| Op::Edit { u, m }),
        2 => (0..3usize, 0..64usize).prop_map(|(u, m)| Op::Delete { u, m }),
        3 => (0..3usize, 0..64usize, 0..3usize, any::<bool>()).prop_map(|(u, m, e, add)| Op::React { u, m, e, add }),
        2 => (0..3usize, 0..3usize).prop_map(|(u, c)| Op::Join { u, c }),
        2 => (0..3usize, 0..3usize).prop_map(|(u, c)| Op::Leave { u, c }),
        1 => (0..3usize).prop_map(|u| Op::Connect { u }),
        1 => (0..3usize).prop_map(|u| Op::Disconnect { u }),
        2 => (0..3usize).prop_map(|u| Op::Resume { u }),
    ]
}

/// A socket read by a background task into a shared list.
struct Reader {
    stop: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Slot {
    frames: Arc<Mutex<Vec<Value>>>,
    last_seq: u64,
    reader: Option<Reader>,
}

impl Slot {
    async fn connect(&mut self, c: &Ctx, u: usize, epoch: &str) -> Result<(), String> {
        if self.reader.is_some() {
            return Ok(());
        }
        let mut s: Sock = c
            .connect(u, Some(self.last_seq), Some(epoch))
            .await
            .map_err(fail)?;
        s.hello().await.map_err(fail)?;
        let frames = self.frames.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                match s.next(Duration::from_millis(40)).await {
                    Got::Frame(v) => frames.lock().unwrap().push(v),
                    Got::Timeout => {
                        if st.load(Ordering::SeqCst) {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        });
        self.reader = Some(Reader { stop, task });
        Ok(())
    }

    async fn disconnect(&mut self) {
        if let Some(r) = self.reader.take() {
            r.stop.store(true, Ordering::SeqCst);
            let _ = r.task.await;
        }
        self.last_seq = self
            .frames
            .lock()
            .unwrap()
            .iter()
            .filter_map(|f| f["seq"].as_u64())
            .max()
            .unwrap_or(self.last_seq)
            .max(self.last_seq);
    }

    fn has_posted(&self, ts: u64) -> bool {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f["type"] == "message_posted" && f["message"]["ts"] == ts)
    }
}

struct Posted {
    conv: usize,
    op_index: usize,
    members_then: [bool; 3],
    deleted: bool,
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

const EMOJI: [&str; 3] = [":+1:", ":tada:", ":eyes:"];

async fn run_ops(ops: Vec<Op>) -> Result<(), String> {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.socket_queue = 100_000),
        ..Opts::default()
    })
    .await;
    let c = ctx_of(&srv.base).await;
    let convs = [
        c.channel(0, "channel", &[1, 2]).await.map_err(fail)?,
        c.channel(0, "channel", &[1, 2]).await.map_err(fail)?,
        c.channel(1, "channel", &[0, 2]).await.map_err(fail)?,
    ];
    let sync = c.channel(0, "channel", &[1, 2]).await.map_err(fail)?;
    let (seq0, epoch) = c.head(0).await.map_err(fail)?;
    let mut members = [[true; 3]; 3]; // members[conv][user]
    let mut left = [[false; 3]; 3];
    let mut joins: Vec<(usize, usize, usize)> = vec![];
    let mut posted: BTreeMap<u64, Posted> = BTreeMap::new();
    let mut order: Vec<u64> = vec![];
    let mut slots: Vec<Slot> = (0..3)
        .map(|_| Slot {
            last_seq: seq0,
            ..Slot::default()
        })
        .collect();
    let mut retried: HashSet<String> = HashSet::new();

    for (i, op) in ops.iter().enumerate() {
        match op.clone() {
            Op::Post { u, c: ci, retry } => {
                let key = format!("cm-{i}");
                let body = json!({"text": format!("m{i}"), "client_msg_id": key});
                let r = c
                    .post_body(u, &convs[ci], body.clone())
                    .await
                    .map_err(fail)?;
                if r.status == 201 {
                    let m = r.json();
                    let ts = ts_of(&m);
                    if retry {
                        let again = c.post_body(u, &convs[ci], body).await.map_err(fail)?;
                        if again.status / 100 != 2 || ts_of(&again.json()) != ts {
                            return Err(format!(
                                "op {i}: retry returned {} {}",
                                again.status,
                                again.text()
                            ));
                        }
                        retried.insert(key.clone());
                    }
                    order.push(ts);
                    posted.insert(
                        ts,
                        Posted {
                            conv: ci,
                            op_index: i,
                            members_then: members[ci],
                            deleted: false,
                        },
                    );
                } else if r.status >= 500 {
                    return Err(format!("op {i}: post answered {}", r.status));
                } else if members[ci][u] && r.status != 409 {
                    return Err(format!(
                        "op {i}: a member's post answered {} {}",
                        r.status,
                        r.text()
                    ));
                }
            }
            Op::Edit { u, m } => {
                if order.is_empty() {
                    continue;
                }
                let ts = order[m % order.len()];
                let p = &posted[&ts];
                let path = c.w(&format!("/conversations/{}/messages/{ts}", convs[p.conv]));
                let r = c
                    .patch(u, &path, json!({"text": format!("edited {i}")}))
                    .await
                    .map_err(fail)?;
                if r.status >= 500 {
                    return Err(format!("op {i}: edit answered {}", r.status));
                }
            }
            Op::Delete { u, m } => {
                if order.is_empty() {
                    continue;
                }
                let ts = order[m % order.len()];
                let p = &posted[&ts];
                let path = c.w(&format!("/conversations/{}/messages/{ts}", convs[p.conv]));
                let r = c.delete(u, &path).await.map_err(fail)?;
                if r.status >= 500 {
                    return Err(format!("op {i}: delete answered {}", r.status));
                }
                if r.status == 204 {
                    posted.get_mut(&ts).unwrap().deleted = true;
                }
            }
            Op::React { u, m, e, add } => {
                if order.is_empty() {
                    continue;
                }
                let ts = order[m % order.len()];
                let p = &posted[&ts];
                let path = c.w(&format!(
                    "/conversations/{}/messages/{ts}/reactions/{}",
                    convs[p.conv],
                    pct(EMOJI[e])
                ));
                let r = if add {
                    c.put(u, &path, json!({})).await
                } else {
                    c.delete(u, &path).await
                }
                .map_err(fail)?;
                if r.status >= 500 {
                    return Err(format!("op {i}: reaction answered {}", r.status));
                }
            }
            Op::Join { u, c: ci } => {
                let r = c
                    .post(
                        u,
                        &c.w(&format!("/conversations/{}/join", convs[ci])),
                        json!({}),
                    )
                    .await
                    .map_err(fail)?;
                if r.status / 100 == 2 {
                    if !members[ci][u] {
                        joins.push((u, ci, i));
                    }
                    members[ci][u] = true;
                } else if r.status >= 500 {
                    return Err(format!("op {i}: join answered {}", r.status));
                }
            }
            Op::Leave { u, c: ci } => {
                let r = c
                    .post(
                        u,
                        &c.w(&format!("/conversations/{}/leave", convs[ci])),
                        json!({}),
                    )
                    .await
                    .map_err(fail)?;
                if r.status / 100 == 2 {
                    members[ci][u] = false;
                    left[ci][u] = true;
                } else if r.status >= 500 {
                    return Err(format!("op {i}: leave answered {}", r.status));
                }
            }
            Op::Connect { u } => slots[u].connect(&c, u, &epoch).await?,
            Op::Disconnect { u } => slots[u].disconnect().await,
            Op::Resume { u } => {
                slots[u].disconnect().await;
                slots[u].connect(&c, u, &epoch).await?;
            }
        }
    }

    // Everyone catches up: reconnect, then a sentinel orders the end of the log.
    for (u, s) in slots.iter_mut().enumerate() {
        s.connect(&c, u, &epoch).await?;
    }
    let end = ts_of(&c.say(0, &sync, "end").await.map_err(fail)?);
    for _ in 0..250 {
        if slots.iter().all(|s| s.has_posted(end)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for (u, s) in slots.iter().enumerate() {
        if !s.has_posted(end) {
            return Err(format!("user {u} never received the end sentinel"));
        }
    }
    for s in slots.iter_mut() {
        s.disconnect().await;
    }

    // 1. Per socket stream: seq strictly increasing across every reconnect.
    for (u, s) in slots.iter().enumerate() {
        let seqs: Vec<u64> = s
            .frames
            .lock()
            .unwrap()
            .iter()
            .filter_map(|f| f["seq"].as_u64())
            .collect();
        if !seqs.windows(2).all(|w| w[0] < w[1]) {
            return Err(format!("user {u}: seq not strictly increasing: {seqs:?}"));
        }
    }

    // 2. The log itself is gapless.
    let logged: Vec<u64> = srv
        .storage()
        .events_raw(&c.ws, 0, 1_000_000)
        .map_err(|e| e.to_string())?
        .iter()
        .map(|e| e.seq)
        .collect();
    if !logged.windows(2).all(|w| w[1] == w[0] + 1) {
        return Err(format!("the event log has gaps: {logged:?}"));
    }

    // 3. ts strictly increases per conversation in log order.
    let mut by_seq: BTreeMap<u64, (String, u64)> = BTreeMap::new();
    for s in &slots {
        for f in s.frames.lock().unwrap().iter() {
            if f["type"] == "message_posted" {
                by_seq.insert(
                    f["seq"].as_u64().unwrap_or(0),
                    (
                        f["message"]["conversation"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned(),
                        ts_of(&f["message"]),
                    ),
                );
            }
        }
    }
    let mut last: HashMap<String, u64> = HashMap::new();
    for (seq, (conv, ts)) in &by_seq {
        let l = last.entry(conv.clone()).or_insert(0);
        if ts <= l {
            return Err(format!(
                "ts {ts} at seq {seq} does not exceed {l} in {conv}"
            ));
        }
        *l = *ts;
    }

    // 4. No post event reaches someone who was not and never became a member.
    for (u, s) in slots.iter().enumerate() {
        for f in s
            .frames
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f["type"] == "message_posted")
        {
            let ts = ts_of(&f["message"]);
            let Some(p) = posted.get(&ts) else { continue };
            let allowed = p.members_then[u]
                || joins
                    .iter()
                    .any(|(ju, jc, ji)| *ju == u && *jc == p.conv && *ji > p.op_index);
            if !allowed {
                return Err(format!(
                    "user {u} received a post of conversation {} they were never in at that time",
                    p.conv
                ));
            }
        }
    }

    // 5. A retry never duplicates; history holds exactly the live messages.
    for (ci, conv) in convs.iter().enumerate() {
        let author_view = (0..3).find(|u| members[ci][*u]);
        let Some(viewer) = author_view else { continue };
        let h = c.history(viewer, conv, "limit=200").await.map_err(fail)?;
        let mut keys = HashSet::new();
        let mut users = 0;
        for m in h["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["kind"] == "user")
        {
            users += 1;
            if let Some(k) = m["client_msg_id"].as_str()
                && !keys.insert(k.to_owned())
            {
                return Err(format!("client_msg_id {k} appears twice in history"));
            }
        }
        let want = posted
            .values()
            .filter(|p| p.conv == ci && !p.deleted)
            .count();
        if users != want {
            return Err(format!(
                "conversation {ci}: history has {users} messages, the model {want} (retries: {})",
                retried.len()
            ));
        }
    }

    // 6. A socket that stayed in a conversation reconstructs exactly what a fresh read shows.
    for (u, s) in slots.iter().enumerate() {
        for (ci, conv) in convs.iter().enumerate() {
            if left[ci][u] || !members[ci][u] {
                continue;
            }
            let mut texts: BTreeMap<u64, String> = BTreeMap::new();
            let mut reacts: BTreeMap<u64, BTreeMap<String, u64>> = BTreeMap::new();
            let frames = s.frames.lock().unwrap().clone();
            let mut sorted: Vec<&Value> = frames.iter().filter(|f| f["seq"].is_u64()).collect();
            sorted.sort_by_key(|f| f["seq"].as_u64());
            sorted.dedup_by_key(|f| f["seq"].as_u64());
            for f in sorted {
                let in_conv = f["message"]["conversation"] == conv.as_str()
                    || f["conversation"] == conv.as_str();
                if !in_conv {
                    continue;
                }
                match f["type"].as_str().unwrap_or("") {
                    "message_posted" | "message_updated" if f["message"]["kind"] == "user" => {
                        let ts = ts_of(&f["message"]);
                        texts.insert(ts, f["message"]["text"].as_str().unwrap_or("").to_owned());
                        let mut r = BTreeMap::new();
                        for e in f["message"]["reactions"].as_array().into_iter().flatten() {
                            r.insert(
                                e["emoji"].as_str().unwrap_or("").to_owned(),
                                e["count"].as_u64().unwrap_or(0),
                            );
                        }
                        reacts.insert(ts, r);
                    }
                    "message_deleted" => {
                        let ts = f["ts"].as_u64().unwrap_or(0);
                        texts.remove(&ts);
                        reacts.remove(&ts);
                    }
                    "reaction_changed" => {
                        let ts = f["ts"].as_u64().unwrap_or(0);
                        if let Some(r) = reacts.get_mut(&ts) {
                            let e = f["reaction"]["emoji"].as_str().unwrap_or("").to_owned();
                            let n = f["reaction"]["count"].as_u64().unwrap_or(0);
                            if n == 0 {
                                r.remove(&e);
                            } else {
                                r.insert(e, n);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let h = c.history(u, conv, "limit=200").await.map_err(fail)?;
            let mut fresh_t = BTreeMap::new();
            let mut fresh_r: BTreeMap<u64, BTreeMap<String, u64>> = BTreeMap::new();
            for m in h["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["kind"] == "user")
            {
                let ts = ts_of(m);
                fresh_t.insert(ts, m["text"].as_str().unwrap_or("").to_owned());
                let mut r = BTreeMap::new();
                for e in m["reactions"].as_array().into_iter().flatten() {
                    r.insert(
                        e["emoji"].as_str().unwrap_or("").to_owned(),
                        e["count"].as_u64().unwrap_or(0),
                    );
                }
                fresh_r.insert(ts, r);
            }
            if texts != fresh_t {
                return Err(format!(
                    "user {u} conversation {ci}: reconstructed texts {texts:?} differ from history {fresh_t:?}"
                ));
            }
            if reacts != fresh_r {
                return Err(format!(
                    "user {u} conversation {ci}: reconstructed reactions {reacts:?} differ from history {fresh_r:?}"
                ));
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 10, max_shrink_iters: 24, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn random_interleavings_keep_every_ordering_invariant(ops in proptest::collection::vec(op(), 8..36)) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let r = rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), run_ops(ops.clone())).await });
        match r {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(TestCaseError::fail(e)),
            Err(_) => return Err(TestCaseError::fail("the case timed out")),
        }
    }
}

async fn concurrent_writers(per_user: [usize; 3]) -> Result<(), String> {
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1, 2]).await.map_err(fail)?;
    let (seq0, epoch) = c.head(0).await.map_err(fail)?;
    let mut live = vec![];
    for u in 0..3 {
        let mut s = c.connect(u, Some(seq0), Some(&epoch)).await.map_err(fail)?;
        s.hello().await.map_err(fail)?;
        live.push(s);
    }
    let total: usize = per_user.iter().sum();
    let mut futs = vec![];
    for (u, n) in per_user.iter().enumerate() {
        for k in 0..*n {
            let (c, conv) = (&c, conv.clone());
            futs.push(async move { c.say(u, &conv, &format!("u{u}-{k}")).await });
        }
    }
    let mut ts = vec![];
    for r in futures::future::join_all(futs).await {
        ts.push(ts_of(&r.map_err(fail)?));
    }
    let uniq: HashSet<u64> = ts.iter().copied().collect();
    if uniq.len() != total {
        return Err("duplicate ts under concurrent writers".into());
    }
    let mut want = ts.clone();
    want.sort_unstable();
    for (u, s) in live.iter_mut().enumerate() {
        let mut got = vec![];
        let mut seqs = vec![];
        while got.len() < total {
            let f = s
                .wait_ty("message_posted", |f| {
                    f["message"]["conversation"] == conv.as_str()
                })
                .await
                .map_err(fail)?;
            got.push(ts_of(&f["message"]));
            seqs.push(f["seq"].as_u64().unwrap_or(0));
        }
        if got != want {
            return Err(format!("user {u}: live order differs from commit order"));
        }
        if !seqs.windows(2).all(|w| w[0] < w[1]) {
            return Err(format!("user {u}: live seq out of order"));
        }
    }
    // A client that resumes from the start sees the same order.
    let mut replay = c.connect(1, Some(seq0), Some(&epoch)).await.map_err(fail)?;
    replay.hello().await.map_err(fail)?;
    let mut got = vec![];
    while got.len() < total {
        let f = replay
            .wait_ty("message_posted", |f| {
                f["message"]["conversation"] == conv.as_str()
            })
            .await
            .map_err(fail)?;
        got.push(ts_of(&f["message"]));
    }
    if got != want {
        return Err("replay order differs from commit order".into());
    }
    let h = c.history(0, &conv, "limit=200").await.map_err(fail)?;
    let hist: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    let mut asc = hist.clone();
    asc.reverse();
    if asc != want {
        return Err("history differs from commit order".into());
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 6, max_shrink_iters: 8, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn concurrent_writers_then_every_replay_equals_the_commit_order(a in 1..10usize, b in 1..10usize, d in 0..10usize) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let r = rt.block_on(async { tokio::time::timeout(Duration::from_secs(60), concurrent_writers([a, b, d])).await });
        match r {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(TestCaseError::fail(e)),
            Err(_) => return Err(TestCaseError::fail("the case timed out")),
        }
    }
}

// ================================================================ faults

#[tokio::test]
async fn a_socket_cut_mid_frame_or_claiming_a_huge_frame_leaves_the_server_healthy() {
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1]).await.unwrap();
    let mut watcher = c.live(1).await.map_err(fail).unwrap();
    let addr: SocketAddr = srv.base.trim_start_matches("http://").parse().unwrap();
    // The sample nonce of RFC 6455, not a secret.
    let nonce = ["dGhlIHNhbXBsZS", "Bub25jZQ=="].concat();
    let upgrade = format!(
        "GET /v1/workspaces/{}/events?after=0 HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {nonce}\r\nSec-WebSocket-Version: 13\r\nAuthorization: Bearer tok-alice\r\n\r\n",
        c.ws
    );
    // Cut in the middle of a client frame.
    for tail in [
        vec![0x81u8, 0x85, 1, 2, 3, 4, 5, 6], // 5 payload bytes promised, 2 sent
        vec![0x81u8, 0xFF, 0, 0, 1, 0, 0, 0, 0, 0, 1, 2, 3, 4], // a 2^40 byte frame claimed
        vec![0x81u8],                         // a lone header byte
    ] {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        s.write_all(upgrade.as_bytes()).await.unwrap();
        let mut buf = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101"),
            "upgrade refused"
        );
        s.write_all(&tail).await.unwrap();
        s.flush().await.unwrap();
        drop(s);
    }
    // The server still serves, still fans out, and the cut sockets are gone.
    let m = c.say(0, &conv, "still here").await.unwrap();
    watcher.wait_posted(ts_of(&m)).await.map_err(fail).unwrap();
    let mut again = c.live(0).await.map_err(fail).unwrap();
    let m2 = c.say(1, &conv, "and again").await.unwrap();
    again.wait_posted(ts_of(&m2)).await.map_err(fail).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_consumer_is_cut_off_without_disturbing_others_and_resumes_without_loss() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| {
            c.socket_queue = 4;
            c.limits.message_bytes = 2_000_000;
        }),
        ..Opts::default()
    })
    .await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1, 2]).await.unwrap();
    let (seq0, epoch) = c.head(1).await.map_err(fail).unwrap();
    let mut slow = c
        .connect(1, Some(seq0), Some(&epoch))
        .await
        .map_err(fail)
        .unwrap();
    slow.hello().await.map_err(fail).unwrap();
    let mut fast = c
        .connect(2, Some(seq0), Some(&epoch))
        .await
        .map_err(fail)
        .unwrap();
    fast.hello().await.map_err(fail).unwrap();
    let text = "y".repeat(1_500_000);
    let mut sent = vec![];
    let reader = tokio::spawn(async move {
        let mut got = vec![];
        while got.len() < 24 {
            match fast.next(Duration::from_secs(60)).await {
                Got::Frame(f) if f["type"] == "message_posted" => got.push(ts_of(&f["message"])),
                Got::Frame(_) => {}
                other => panic!("the fast consumer stopped: {other:?}"),
            }
        }
        got
    });
    for _ in 0..24 {
        sent.push(ts_of(&c.say(0, &conv, &text).await.unwrap()));
    }
    assert_eq!(
        reader.await.unwrap(),
        sent,
        "the fast consumer lost or reordered events"
    );
    assert_eq!(
        slow.closed().await,
        Some(4008),
        "the slow consumer is closed with 4008"
    );
    let last = slow
        .seen
        .iter()
        .filter_map(|f| f["seq"].as_u64())
        .max()
        .unwrap_or(seq0);
    let mut back = c
        .connect(1, Some(last), Some(&epoch))
        .await
        .map_err(fail)
        .unwrap();
    back.hello().await.map_err(fail).unwrap();
    let got_before: Vec<u64> = slow
        .seen
        .iter()
        .filter(|f| f["type"] == "message_posted")
        .map(|f| ts_of(&f["message"]))
        .collect();
    let mut got = got_before.clone();
    while got.len() < sent.len() {
        let f = back
            .wait_ty("message_posted", |_| true)
            .await
            .map_err(fail)
            .unwrap();
        got.push(ts_of(&f["message"]));
    }
    assert_eq!(got, sent, "resuming after the cut lost or repeated events");
}

struct Restartable {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<std::io::Result<()>>>,
}

impl Restartable {
    async fn boot(dir: tempfile::TempDir, at: SocketAddr, clock: Option<Arc<ManualClock>>) -> Self {
        let listener = tokio::net::TcpListener::bind(at).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut cfg = Config::new(&format!("http://{addr}"), dir.path());
        cfg.dev_tokens = ["alice", "bob", "carol"]
            .iter()
            .map(|h| (format!("tok-{h}"), (*h).to_owned()))
            .collect();
        cfg.seed_demo = true;
        let state = match clock {
            Some(c) => AppState::open_with_clock(cfg, c).expect("state"),
            None => AppState::open(cfg).expect("state"),
        };
        let (tx, rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            parla_server::serve_with_shutdown(listener, state, async {
                let _ = rx.await;
            })
            .await
        });
        Self {
            dir,
            addr,
            stop: Some(tx),
            task: Some(task),
        }
    }

    async fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(10), t).await;
        }
    }

    async fn restart(&mut self) {
        self.stop().await;
        let dir = std::mem::replace(&mut self.dir, tempfile::tempdir().unwrap());
        *self = Self::boot(dir, self.addr, None).await;
    }

    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Restartable {
    fn drop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
    }
}

#[tokio::test]
async fn a_restart_closes_sockets_with_4010_keeps_the_epoch_and_clients_resume_without_loss() {
    let mut srv = Restartable::boot(
        tempfile::tempdir().unwrap(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await;
    let c = ctx_of(&srv.base()).await;
    let conv = c.channel(0, "channel", &[1]).await.unwrap();
    let (_, epoch) = c.head(1).await.map_err(fail).unwrap();
    let mut s = c.live(1).await.map_err(fail).unwrap();
    let before = c.say(0, &conv, "before").await.unwrap();
    let e = s.wait_posted(ts_of(&before)).await.map_err(fail).unwrap();
    let applied = e["seq"].as_u64().unwrap();
    srv.restart().await;
    assert_eq!(
        s.closed().await,
        Some(4010),
        "a graceful stop closes sockets with 4010"
    );
    // The same credentials and ids keep working: the data directory is the identity.
    let c2 = ctx_of(&srv.base()).await;
    assert_eq!(
        c2.head(1).await.map_err(fail).unwrap().1,
        epoch,
        "the epoch changed across a restart"
    );
    let after = c2.say(0, &conv, "after").await.unwrap();
    assert!(
        ts_of(&after) > ts_of(&before),
        "ts went backwards across a restart"
    );
    let mut back = c2
        .connect(1, Some(applied), Some(&epoch))
        .await
        .map_err(fail)
        .unwrap();
    let h = back.hello().await.map_err(fail).unwrap();
    assert!(h["seq"].as_u64().unwrap() > applied);
    let f = back
        .wait_ty("message_posted", |f| {
            f["message"]["conversation"] == conv.as_str()
        })
        .await
        .map_err(fail)
        .unwrap();
    assert_eq!(
        ts_of(&f["message"]),
        ts_of(&after),
        "resume repeated or skipped events"
    );
    // A different data directory is a different log: the old epoch gets a reset.
    srv.stop().await;
    let fresh = Restartable::boot(
        tempfile::tempdir().unwrap(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await;
    let c3 = ctx_of(&fresh.base()).await;
    let mut s3 = c3
        .connect(1, Some(applied), Some(&epoch))
        .await
        .map_err(fail)
        .unwrap();
    s3.hello().await.map_err(fail).unwrap();
    s3.wait_ty("reset", |_| true).await.map_err(fail).unwrap();
}

fn inject(srv: &TestServer, name: &str, event_type: &str) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch(&format!(
        "CREATE TRIGGER {name} BEFORE INSERT ON events WHEN NEW.type = '{event_type}' \
         BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
    ))
    .unwrap();
    db
}

fn head_seq(srv: &TestServer) -> u64 {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |r| {
        r.get::<_, i64>(0)
    })
    .unwrap() as u64
}

#[tokio::test]
async fn a_write_that_fails_midway_applies_nothing_and_emits_nothing() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1]).await.unwrap();
    let ok = c.say(0, &conv, "kept").await.unwrap();
    let mut s = c.live(1).await.map_err(fail).unwrap();
    let seq_before = head_seq(&srv);
    let db = inject(&srv, "fail_post", "message_posted");

    let key = "retry-after-failure";
    let r = c
        .post_body(0, &conv, json!({"text": "doomed", "client_msg_id": key}))
        .await
        .unwrap();
    assert!(r.status >= 500, "a failed write answered {}", r.status);
    assert!(
        r.json()["error"]["code"].is_string(),
        "the failure has no error body"
    );
    assert_eq!(head_seq(&srv), seq_before, "a failed write consumed a seq");
    let h = c.history(0, &conv, "").await.unwrap();
    assert_eq!(
        h["messages"].as_array().unwrap().len(),
        1,
        "a half-applied message is visible"
    );
    let n: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE conversation = ?1 AND text = 'doomed'",
            [&conv],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0, "the failed message row survived the rollback");
    let seen = s.drain().await;
    assert!(
        !seen.iter().any(|f| f["type"] == "message_posted"),
        "an event was emitted for a failed write"
    );

    // Once the fault is gone, the retry with the same key creates exactly one message with the next seq.
    db.execute_batch("DROP TRIGGER fail_post").unwrap();
    let r = c
        .post_body(0, &conv, json!({"text": "doomed", "client_msg_id": key}))
        .await
        .unwrap();
    assert_eq!(r.status, 201, "{}", r.text());
    let e = s
        .wait_ty("message_posted", |_| true)
        .await
        .map_err(fail)
        .unwrap();
    assert_eq!(
        e["seq"].as_u64().unwrap(),
        seq_before + 1,
        "the retry's seq leaves a gap"
    );
    assert!(ts_of(&r.json()) > ts_of(&ok));
    let again = c
        .post_body(0, &conv, json!({"text": "doomed", "client_msg_id": key}))
        .await
        .unwrap();
    assert_eq!(
        ts_of(&again.json()),
        ts_of(&r.json()),
        "the idempotent retry created a second message"
    );

    // Edits, deletes and reactions roll back the same way.
    let seq_before = head_seq(&srv);
    for (name, ty) in [
        ("fail_edit", "message_updated"),
        ("fail_delete", "message_deleted"),
        ("fail_react", "reaction_changed"),
    ] {
        db.execute_batch(&format!(
            "CREATE TRIGGER {name} BEFORE INSERT ON events WHEN NEW.type = '{ty}' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;"
        ))
        .unwrap();
    }
    let path = c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&ok)));
    let r = c.patch(0, &path, json!({"text": "edited"})).await.unwrap();
    assert!(r.status >= 500, "edit answered {}", r.status);
    let r = c.delete(0, &path).await.unwrap();
    assert!(r.status >= 500, "delete answered {}", r.status);
    let r = c
        .put(0, &format!("{path}/reactions/%3A%2B1%3A"), json!({}))
        .await
        .unwrap();
    assert!(r.status >= 500, "reaction answered {}", r.status);
    assert_eq!(
        head_seq(&srv),
        seq_before,
        "failed writes consumed seq values"
    );
    let g = c.get(0, &path).await.unwrap().ok(200).unwrap();
    assert_eq!(g["text"], "kept");
    assert!(
        g["edited"].is_null() && g["reactions"].as_array().is_none_or(Vec::is_empty),
        "partial state: {g}"
    );
}

fn blobs_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if !p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("org.db"))
            {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test]
async fn a_file_row_whose_blob_is_missing_answers_with_an_error_body_and_the_server_carries_on() {
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1]).await.unwrap();
    let bytes = b"blob that will vanish".to_vec();
    let created = c
        .post(0, &c.w("/files"), json!({"name": "v.txt", "mime": "text/plain", "size": bytes.len(), "idempotency_key": "vanish"}))
        .await
        .unwrap()
        .ok(201)
        .unwrap();
    let put = reqwest::Client::new()
        .put(created["upload"]["url"].as_str().unwrap())
        .body(bytes)
        .send()
        .await
        .unwrap();
    assert!(put.status().is_success());
    let id = created["file"]["id"].as_str().unwrap().to_owned();
    let done = c
        .post(0, &c.w(&format!("/files/{id}/complete")), json!({}))
        .await
        .unwrap();
    assert!(done.status / 100 == 2);
    let url = created["file"]["url"].as_str().unwrap().to_owned();
    let m = c
        .post_body(0, &conv, json!({"text": "has a file", "files": [id]}))
        .await
        .unwrap()
        .ok(201)
        .unwrap();
    let blobs = blobs_under(srv.dir.path());
    assert!(!blobs.is_empty(), "no blob on disk");
    for b in &blobs {
        std::fs::remove_file(b).unwrap();
    }
    let r = reqwest::Client::new()
        .get(&url)
        .bearer_auth("tok-alice")
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let body: Value = serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null);
    assert!(status >= 400, "a missing blob answered {status}");
    assert!(
        body["error"]["code"].is_string(),
        "no error body for a missing blob: {body}"
    );
    // The message and the rest of the server are fine, and the file can still be deleted.
    let g = c
        .get(
            1,
            &c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&m))),
        )
        .await
        .unwrap()
        .ok(200)
        .unwrap();
    assert_eq!(g["files"][0]["id"], id.as_str());
    c.say(0, &conv, "alive").await.unwrap();
    let r = c.delete(0, &c.w(&format!("/files/{id}"))).await.unwrap();
    assert!(
        r.status == 204 || r.status == 404,
        "deleting the damaged file answered {}",
        r.status
    );
}

#[tokio::test]
async fn corrupt_and_truncated_uploads_never_become_files_or_crash_the_server() {
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[]).await.unwrap();
    // Complete before any byte arrived.
    let created = c
        .post(
            0,
            &c.w("/files"),
            json!({"name": "a.png", "mime": "image/png", "size": 100, "idempotency_key": "early"}),
        )
        .await
        .unwrap()
        .ok(201)
        .unwrap();
    let id = created["file"]["id"].as_str().unwrap().to_owned();
    let r = c
        .post(0, &c.w(&format!("/files/{id}/complete")), json!({}))
        .await
        .unwrap();
    assert!(
        r.status / 100 == 4,
        "completing an empty upload answered {}",
        r.status
    );
    let r = c.post_body(0, &conv, json!({"files": [id]})).await.unwrap();
    assert_eq!(r.status, 400, "an unfinished file was attached");
    // A PNG header followed by garbage: accepted as bytes, never decoded into a 500.
    let mut garbage = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    garbage.extend((0..200u32).map(|i| (i * 7 % 251) as u8));
    let created = c
        .post(0, &c.w("/files"), json!({"name": "bad.png", "mime": "image/png", "size": garbage.len(), "idempotency_key": "garbage"}))
        .await
        .unwrap()
        .ok(201)
        .unwrap();
    let put = reqwest::Client::new()
        .put(created["upload"]["url"].as_str().unwrap())
        .body(garbage)
        .send()
        .await
        .unwrap();
    assert!(
        put.status().is_success(),
        "upload answered {}",
        put.status()
    );
    let fid = created["file"]["id"].as_str().unwrap();
    let done = c
        .post(0, &c.w(&format!("/files/{fid}/complete")), json!({}))
        .await
        .unwrap();
    assert!(
        done.status < 500,
        "completing a corrupt image answered {}",
        done.status
    );
    let url = created["file"]["url"].as_str().unwrap();
    for q in ["", "?w=64", "?w=360"] {
        let r = reqwest::Client::new()
            .get(format!("{url}{q}"))
            .bearer_auth("tok-alice")
            .send()
            .await
            .unwrap();
        assert!(
            r.status().as_u16() < 500,
            "{q} of a corrupt image answered {}",
            r.status()
        );
    }
    // A body longer than declared is refused and leaves no file behind.
    let created = c
        .post(0, &c.w("/files"), json!({"name": "long.bin", "mime": "application/octet-stream", "size": 4, "idempotency_key": "long"}))
        .await
        .unwrap()
        .ok(201)
        .unwrap();
    let put = reqwest::Client::new()
        .put(created["upload"]["url"].as_str().unwrap())
        .body(vec![0u8; 64])
        .send()
        .await
        .unwrap();
    assert_eq!(put.status().as_u16(), 413);
    let fid = created["file"]["id"].as_str().unwrap();
    let done = c
        .post(0, &c.w(&format!("/files/{fid}/complete")), json!({}))
        .await
        .unwrap();
    assert!(
        done.status / 100 == 4,
        "completing after a refused upload answered {}",
        done.status
    );
    c.say(0, &conv, "alive").await.unwrap();
}

#[tokio::test]
async fn a_clock_that_steps_backwards_never_makes_ts_go_backwards() {
    let clock = Arc::new(ManualClock::new(1_800_000_000_000_000));
    let srv = TestServer::start_with_clock(clock.clone(), Opts::default()).await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[1]).await.unwrap();
    let mut s = c.live(1).await.map_err(fail).unwrap();
    let mut tss = vec![];
    for i in 0..3 {
        clock.advance(1_000);
        tss.push(ts_of(&c.say(0, &conv, &format!("fwd{i}")).await.unwrap()));
    }
    clock.step_back(3_600_000_000);
    for i in 0..3 {
        tss.push(ts_of(&c.say(0, &conv, &format!("back{i}")).await.unwrap()));
    }
    clock.set(1_800_000_000_100_000);
    tss.push(ts_of(&c.say(0, &conv, "same").await.unwrap()));
    assert!(
        tss.windows(2).all(|w| w[0] < w[1]),
        "ts went backwards: {tss:?}"
    );
    let mut got = vec![];
    while got.len() < tss.len() {
        let f = s
            .wait_ty("message_posted", |f| {
                f["message"]["conversation"] == conv.as_str()
            })
            .await
            .map_err(fail)
            .unwrap();
        got.push(ts_of(&f["message"]));
    }
    assert_eq!(got, tss, "delivery order differs from commit order");
    let h = c.history(1, &conv, "").await.unwrap();
    let mut hist: Vec<u64> = h["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(ts_of)
        .collect();
    hist.reverse();
    assert_eq!(hist, tss);
}

#[tokio::test]
async fn a_busy_database_makes_writes_wait_then_succeed_and_reads_carry_on() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[]).await.unwrap();
    c.say(0, &conv, "first").await.unwrap();
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let c2 = ctx_of(&srv.base).await;
    let conv2 = conv.clone();
    let writer = tokio::spawn(async move {
        c2.post_body(0, &conv2, json!({"text": "waits"}))
            .await
            .map(|r| r.status)
    });
    // Reads are not blocked by the write lock.
    let h = c.history(0, &conv, "").await.unwrap();
    assert_eq!(h["messages"].as_array().unwrap().len(), 1);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!writer.is_finished(), "the write did not wait for the lock");
    db.execute_batch("COMMIT").unwrap();
    assert_eq!(writer.await.unwrap().map_err(fail).unwrap(), 201);
    let h = c.history(0, &conv, "").await.unwrap();
    assert_eq!(h["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_database_busy_for_longer_than_the_timeout_answers_unavailable_and_recovers() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let c = ctx_of(&srv.base).await;
    let conv = c.channel(0, "channel", &[]).await.unwrap();
    let seq = head_seq(&srv);
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let r = c
        .post_body(0, &conv, json!({"text": "too late"}))
        .await
        .unwrap();
    assert!(
        r.status == 503 || r.status == 500,
        "a stuck write answered {}",
        r.status
    );
    assert!(
        r.json()["error"]["code"].is_string(),
        "no error body: {}",
        r.text()
    );
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(head_seq(&srv), seq, "the timed out write left an event");
    let h = c.history(0, &conv, "").await.unwrap();
    assert!(
        h["messages"].as_array().unwrap().is_empty(),
        "a timed out write left a message"
    );
    c.say(0, &conv, "recovered").await.unwrap();
}
