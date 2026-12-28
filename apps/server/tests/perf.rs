//! The performance budgets of the server spec, section 12.
//!
//! Ignored by default: run it with `mise run server:perf`, which builds the
//! server with the `perf` profile and points `PARLA_PERF_BIN` at it. The test
//! seeds a database in process, starts the real binary on it, and measures
//! over HTTP and WebSocket from this process (itself a debug build, so the
//! client side adds to every latency: the numbers are upper bounds).
//!
//! Without `PARLA_PERF_BIN` it measures the debug binary, writes the summary
//! and asserts nothing (the budgets are for an optimised build).

use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use parla_server::auth::tokens::sha256_hex;
use parla_server::store::{
    NewSession, NewUser, OpenOptions, SqliteStorage, Storage, statements_on_this_thread,
};
use protocol::{ConversationKind, CreateConversation, PostMessage};
use serde_json::json;
use server_conformance::Settings;
use server_conformance::ctx::{Ctx, Sock, ts_of};

const USERS: usize = 1100;
const SOCKETS: usize = 1000;
const IDLE_USERS: usize = 50;
const CONVERSATIONS: usize = 500;
const BIG_MESSAGES: usize = 30_000;
const POSTS: usize = 200;

fn token(i: usize) -> String {
    format!("tok-{i:04}")
}

/// The access token of user `i`'s signed-in session: what a real client's
/// socket carries, looked up in the database (a development token is not).
fn session_token(i: usize) -> String {
    format!("session-{i:04}")
}

fn handle(i: usize) -> String {
    format!("u{i:04}")
}

struct Seeded {
    dir: tempfile::TempDir,
    big: String,
    general: String,
    ws: String,
    seed_s: f64,
    boot: (u64, f64),
}

fn seed() -> Seeded {
    let started = Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let s = SqliteStorage::open(&path, OpenOptions::default().with_statement_count()).unwrap();
    s.create_org("Perf").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut ids = vec![];
    for i in 0..USERS {
        let u = s
            .create_user(NewUser {
                handle: handle(i),
                email: Some(format!("{}@example.org", handle(i))),
                display_name: format!("User {i}"),
                org_role: if i == 0 {
                    "owner".into()
                } else {
                    String::new()
                },
                ..NewUser::default()
            })
            .unwrap();
        s.add_workspace_member(&ws, &u.id, if i == 0 { "owner" } else { "member" })
            .unwrap();
        ids.push(u.id);
    }
    let in_a_day = s.now_us() + 86_400_000_000;
    for (i, user) in ids.iter().enumerate().take(SOCKETS) {
        s.issue_session(&NewSession {
            user,
            device_name: "perf",
            device_kind: "desktop",
            scope: "chat",
            access_hash: &sha256_hex(&session_token(i)),
            access_expires: in_a_day,
            refresh_hash: &sha256_hex(&format!("refresh-{i:04}")),
            refresh_expires: in_a_day,
            code_hash: None,
            address: "",
            method: "password",
            source_ip: None,
        })
        .unwrap();
    }
    let chan = |name: &str, members: Vec<String>| CreateConversation {
        kind: Some(ConversationKind::Channel),
        name: Some(name.into()),
        member_ids: members,
        ..Default::default()
    };
    let general = s
        .create_conversation(&ws, &ids[0], chan("general", ids[1..].to_vec()))
        .unwrap()
        .value
        .id;
    s.set_general_channel(&ws, &general).unwrap();
    for k in 0..30 {
        s.post_message(
            &ws,
            &ids[1 + k % 20],
            &general,
            PostMessage::text(format!("warm {k}")),
        )
        .unwrap();
    }
    // The big conversation: user 0 and a few others, a long history.
    let big = s
        .create_conversation(&ws, &ids[1], chan("big", ids[..4].to_vec()))
        .unwrap()
        .value
        .id;
    for k in 0..BIG_MESSAGES {
        s.post_message(
            &ws,
            &ids[k % 4],
            &big,
            PostMessage::text(format!("message number {k} with some ordinary words in it")),
        )
        .unwrap();
    }
    // Many conversations for user 0.
    for c in 0..CONVERSATIONS - 2 {
        let a = ids[1 + (c * 7) % (USERS - 1)].clone();
        let b = ids[1 + (c * 13 + 5) % (USERS - 1)].clone();
        let conv = s
            .create_conversation(&ws, &ids[0], chan(&format!("room-{c}"), vec![a.clone(), b]))
            .unwrap()
            .value
            .id;
        s.post_message(&ws, &ids[0], &conv, PostMessage::text("first"))
            .unwrap();
        s.post_message(&ws, &a, &conv, PostMessage::text("second"))
            .unwrap();
    }
    // In-process bootstrap: statements and time, away from HTTP and JSON.
    let before = statements_on_this_thread();
    let t = Instant::now();
    let b = s.bootstrap(&ws, &ids[0]).unwrap();
    println!(
        "in-process bootstrap: {} conversations, {} statements, {:.1} ms",
        b.conversations.len(),
        statements_on_this_thread() - before,
        t.elapsed().as_secs_f64() * 1e3
    );
    let boot = (
        statements_on_this_thread() - before,
        t.elapsed().as_secs_f64() * 1e3,
    );
    drop(s);
    Seeded {
        dir,
        big,
        general,
        ws,
        seed_s: started.elapsed().as_secs_f64(),
        boot,
    }
}

struct Server {
    child: Child,
    addr: SocketAddr,
    started: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_addr() -> SocketAddr {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap()
}

fn spawn(bin: &str, data: &std::path::Path) -> Server {
    spawn_with(bin, data, &[])
}

fn spawn_with(bin: &str, data: &std::path::Path, env: &[(&str, &str)]) -> Server {
    let addr = free_addr();
    let tokens: Vec<String> = (0..USERS)
        .map(|i| format!("{}={}", handle(i), token(i)))
        .collect();
    let started = Instant::now();
    let child = Command::new(bin)
        .envs(env.iter().copied())
        .env("PARLA_SERVER_ADDR", addr.to_string())
        .env("PARLA_SERVER_PUBLIC_URL", format!("http://{addr}"))
        .env("PARLA_SERVER_DATA_DIR", data)
        .env("PARLA_SERVER_DEV_TOKENS", tokens.join(","))
        .env("PARLA_SERVER_RATE_LIMITS_ENABLED", "false")
        .env("PARLA_SERVER_LOG_LEVEL", "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn the server binary");
    Server {
        child,
        addr,
        started,
    }
}

/// Waits until the server answers discovery; returns the time since the spawn.
fn wait_serving(s: &mut Server) -> Duration {
    loop {
        if let Ok(Some(st)) = s.child.try_wait() {
            panic!("the server exited at start: {st}");
        }
        if let Ok(mut c) = std::net::TcpStream::connect_timeout(&s.addr, Duration::from_millis(50))
        {
            let req = format!(
                "GET /.well-known/parla HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                s.addr
            );
            c.write_all(req.as_bytes()).unwrap();
            let mut buf = String::new();
            use std::io::Read;
            let _ = c.read_to_string(&mut buf);
            if buf.starts_with("HTTP/1.1 200") {
                return s.started.elapsed();
            }
            eprintln!("discovery answered: {}", buf.lines().next().unwrap_or(""));
        }
        assert!(
            s.started.elapsed() < Duration::from_secs(180),
            "the server never came up"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn rss_kb(pid: u32) -> u64 {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

/// CPU time of a process in milliseconds, 10 ms resolution: from `ps`, or from
/// `/proc` on Linux, where `ps` rounds to a second.
fn cpu_ms(pid: u32) -> u64 {
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // After the name in brackets, `utime` and `stime` are the 12th and
        // 13th fields, in ticks of 10 ms.
        let rest = stat.rsplit(')').next().unwrap_or("");
        let ticks: u64 = rest
            .split_whitespace()
            .skip(11)
            .take(2)
            .filter_map(|t| t.parse::<u64>().ok())
            .sum();
        return ticks * 10;
    }
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let t = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    // [[dd-]hh:]mm:ss[.cc]
    let t = t.rsplit('-').next().unwrap_or("0");
    let mut ms = 0f64;
    for part in t.split(':') {
        ms = ms * 60.0 + part.parse::<f64>().unwrap_or(0.0);
    }
    (ms * 1000.0) as u64
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if v.is_empty() {
        return 0.0;
    }
    let i = ((v.len() as f64 * p).ceil() as usize).clamp(1, v.len()) - 1;
    v[i]
}

struct Row {
    name: &'static str,
    value: String,
    budget: String,
    ok: Option<bool>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "performance budgets: run with `mise run server:perf`"]
async fn server_performance_budgets() {
    let (bin, optimised) = match std::env::var("PARLA_PERF_BIN") {
        Ok(b) => (b, true),
        Err(_) => (env!("CARGO_BIN_EXE_parla-server").to_owned(), false),
    };
    let data = tokio::task::spawn_blocking(seed).await.unwrap();
    let (boot_stmts, boot_inproc_ms) = data.boot;
    let mut rows: Vec<Row> = vec![];
    let mut notes: Vec<String> = vec![];

    // ---- binary size and cold start
    let size = std::fs::metadata(&bin).unwrap().len();
    let mut server = spawn(&bin, data.dir.path());
    let cold = wait_serving(&mut server);
    let pid = server.child.id();
    let base = format!("http://{}", server.addr);
    rows.push(Row {
        name: "Cold start to serving (database of 1 100 users, 30 000 messages)",
        value: format!("{:.0} ms", cold.as_secs_f64() * 1e3),
        budget: "<= 500 ms".into(),
        ok: Some(cold <= Duration::from_millis(500)),
    });
    rows.push(Row {
        name: "Binary size",
        value: format!("{:.2} MB", size as f64 / 1e6),
        budget: "no budget (spike floor 1.5 MB)".into(),
        ok: None,
    });
    let rss_start = rss_kb(pid);

    let tokens: Vec<String> = (0..3).map(token).collect();
    let ctx = Ctx::init(&Settings::new(&base, tokens)).await.expect("ctx");
    assert_eq!(ctx.ws, data.ws);

    // ---- idle RSS with 50 users connected, then per idle socket
    let mut socks: Vec<Sock> = vec![];
    for i in 0..IDLE_USERS {
        let mut s = ctx.connect_token(&session_token(i), None).await.unwrap();
        s.hello().await.unwrap();
        socks.push(s);
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let rss50 = rss_kb(pid);
    rows.push(Row {
        name: "Idle RSS, 50 connected users, 1 100-user database, fresh process",
        value: format!(
            "{:.1} MB (before any client: {:.1} MB)",
            rss50 as f64 / 1024.0,
            rss_start as f64 / 1024.0
        ),
        budget: "<= 64 MB".into(),
        ok: Some(rss50 <= 64 * 1024),
    });
    for i in IDLE_USERS..SOCKETS {
        let mut s = ctx.connect_token(&session_token(i), None).await.unwrap();
        s.hello().await.unwrap();
        socks.push(s);
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let rss1000 = rss_kb(pid);
    let per_socket = (rss1000.saturating_sub(rss50)) as f64 / (SOCKETS - IDLE_USERS) as f64;
    rows.push(Row {
        name: "RSS per idle socket (950 more sockets)",
        value: format!(
            "{per_socket:.1} KB (RSS {:.1} MB at {SOCKETS} sockets)",
            rss1000 as f64 / 1024.0
        ),
        budget: "<= 32 KB".into(),
        ok: Some(per_socket <= 32.0),
    });

    // ---- bootstrap over HTTP, 500 conversations
    let mut boot = vec![];
    for _ in 0..40 {
        let t = Instant::now();
        let r = ctx.get(0, &ctx.w("/bootstrap")).await.unwrap();
        assert_eq!(r.status, 200);
        boot.push(t.elapsed().as_secs_f64() * 1e3);
        assert!(r.json()["conversations"].as_array().unwrap().len() >= CONVERSATIONS);
    }
    let boot_p50 = pct(&mut boot.clone(), 0.5);
    let boot_p95 = pct(&mut boot, 0.95);
    rows.push(Row {
        name: "Bootstrap, 500 conversations, p95 (HTTP, 40 runs, 1 000 idle sockets open)",
        value: format!("{boot_p95:.1} ms (p50 {boot_p50:.1} ms)"),
        budget: "<= 150 ms".into(),
        ok: Some(boot_p95 <= 150.0),
    });
    rows.push(Row {
        name: "Bootstrap, 500 conversations: SQL statements / in-process time",
        value: format!("{boot_stmts} statements, {boot_inproc_ms:.1} ms"),
        budget: "bounded (<= 20), not growing with conversations".into(),
        ok: Some(boot_stmts <= 20),
    });

    // ---- history page on a large conversation
    let mut hist = vec![];
    let newest = ts_of(&ctx.history(0, &data.big, "limit=1").await.unwrap()["messages"][0]);
    for k in 0..200u64 {
        let before = newest.saturating_sub(k * 2_000_000_000 / 7);
        let t = Instant::now();
        let r = ctx
            .get(
                0,
                &ctx.w(&format!(
                    "/conversations/{}/messages?limit=50&before={before}",
                    data.big
                )),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        hist.push(t.elapsed().as_secs_f64() * 1e3);
    }
    rows.push(Row {
        name: "History page (50 messages), 30 000-message conversation, 200 pages",
        value: format!(
            "p50 {:.2} ms, p99 {:.2} ms",
            pct(&mut hist.clone(), 0.5),
            pct(&mut hist, 0.99)
        ),
        budget: "no budget".into(),
        ok: None,
    });

    // ---- post latency on a warm database, 1 100 members, no sockets
    let mut posts = vec![];
    for k in 0..POSTS {
        let t = Instant::now();
        let r = ctx
            .post_body(
                k % 3,
                &data.general,
                json!({"text": format!("latency {k}")}),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 201, "{}", r.text());
        posts.push(t.elapsed().as_secs_f64() * 1e3);
    }
    rows.push(Row {
        name: "Post latency (HTTP), 1 100 members, 1 000 idle sockets open",
        value: format!(
            "p50 {:.2} ms, p99 {:.2} ms",
            pct(&mut posts.clone(), 0.5),
            pct(&mut posts, 0.99)
        ),
        budget: "no budget".into(),
        ok: None,
    });

    // ---- fan-out: post to a channel of 1 100 members with 1 000 sockets open
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(usize, Instant)>();
    let mut readers = vec![];
    for (i, mut s) in socks.into_iter().enumerate() {
        let tx = tx.clone();
        readers.push(tokio::spawn(async move {
            while let Some(t) = s.next_text(Duration::from_secs(300)).await {
                if t.contains("\"message_posted\"") && t.contains("fanout ") {
                    let _ = tx.send((i, Instant::now()));
                }
            }
        }));
    }
    drop(tx);
    let mut fan = vec![];
    let mut first = vec![];
    for k in 0..100usize {
        let t0 = Instant::now();
        let r = ctx
            .post_body(k % 3, &data.general, json!({"text": format!("fanout {k}")}))
            .await
            .unwrap();
        assert_eq!(r.status, 201, "{}", r.text());
        let posted = t0.elapsed();
        let mut got = 0usize;
        let mut last = t0;
        let mut earliest: Option<Instant> = None;
        while got < SOCKETS {
            let (_, at) = tokio::time::timeout(Duration::from_secs(20), rx.recv())
                .await
                .expect("a socket did not receive the post")
                .expect("readers ended");
            earliest.get_or_insert(at);
            last = last.max(at);
            got += 1;
        }
        fan.push((last - t0).as_secs_f64() * 1e3);
        first.push(posted.as_secs_f64() * 1e3);
        let _ = earliest;
    }
    rows.push(Row {
        name: "Post to fan-out, 1 000 connected users (post sent -> last socket received)",
        value: format!(
            "p50 {:.1} ms, p99 {:.1} ms (post response p50 {:.1} ms)",
            pct(&mut fan.clone(), 0.5),
            pct(&mut fan, 0.99),
            pct(&mut first, 0.5)
        ),
        budget: "p99 <= 25 ms".into(),
        ok: None,
    });

    // ---- idle CPU, no traffic
    let c0 = cpu_ms(pid);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let c1 = cpu_ms(pid);
    rows.push(Row {
        name: "Idle CPU over 5 s with 1 000 idle sockets",
        value: format!("{} ms of CPU time", c1.saturating_sub(c0)),
        budget: "0 wake-ups/s (<= 10 ms measured, ps resolution)".into(),
        ok: Some(c1.saturating_sub(c0) <= 10),
    });
    // A full interval: every socket's access is checked again once, and every
    // socket is pinged at most once.
    let c0 = cpu_ms(pid);
    tokio::time::sleep(Duration::from_secs(60)).await;
    let c1 = cpu_ms(pid);
    rows.push(Row {
        name: "Idle CPU over 60 s with 1 000 idle sockets (one access check each)",
        value: format!("{} ms of CPU time", c1.saturating_sub(c0)),
        budget: "<= 120 ms (10 ms per 5 s, pings included)".into(),
        ok: Some(c1.saturating_sub(c0) <= 120),
    });
    for r in readers {
        r.abort();
    }
    drop(ctx);
    drop(server);

    // ---- the call media relay (spec 8.6.9), on a fresh process
    relay::measure(&bin, data.dir.path(), &data.general, &mut rows, &mut notes).await;
    relay::measure_webinar(&bin, data.dir.path(), &data.general, &mut rows, &mut notes).await;

    notes.push(format!(
        "Database seeded in {:.1} s in process ({USERS} users, {CONVERSATIONS} conversations for user 0, {BIG_MESSAGES} messages in one conversation).",
        data.seed_s
    ));
    notes.push(format!(
        "Server binary: `{bin}` ({}). Client: this test process, a debug build, on the same machine: every latency includes its overhead.",
        if optimised { "perf profile" } else { "DEBUG profile, numbers are not comparable with the budgets" }
    ));

    // The fan-out row needs the number, not the string: recompute from the table text.
    let p99: f64 = rows
        .last()
        .and_then(|_| rows.iter().find(|r| r.name.starts_with("Post to fan-out")))
        .and_then(|r| r.value.split("p99 ").nth(1))
        .and_then(|v| v.split(' ').next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::MAX);
    if let Some(r) = rows
        .iter_mut()
        .find(|r| r.name.starts_with("Post to fan-out"))
    {
        r.ok = Some(p99 <= 25.0);
    }

    let mut md = String::from("# Parla Server performance (server spec section 12)\n\n");
    md.push_str("| Measurement | Measured | Budget | Result |\n|---|---|---|---|\n");
    for r in &rows {
        let res = match r.ok {
            Some(true) => "within",
            Some(false) => "OVER",
            None => "n/a",
        };
        md.push_str(&format!(
            "| {} | {} | {} | {res} |\n",
            r.name, r.value, r.budget
        ));
    }
    md.push('\n');
    for n in &notes {
        md.push_str(&format!("- {n}\n"));
    }
    let out: PathBuf = [env!("CARGO_MANIFEST_DIR"), "target", "perf"]
        .iter()
        .collect();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("summary.md"), &md).unwrap();
    println!("\n{md}");
    if optimised {
        let over: Vec<&str> = rows
            .iter()
            .filter(|r| r.ok == Some(false))
            .map(|r| r.name)
            .collect();
        assert!(over.is_empty(), "over budget: {over:?}");
    }
}

/// A light database for the webinar rows alone: `n` people in #general,
/// user 0 its owner.
fn seed_people(n: usize) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let s = SqliteStorage::open(dir.path().join("org.db"), OpenOptions::default()).unwrap();
    s.create_org("Perf").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut ids = vec![];
    for i in 0..n {
        let u = s
            .create_user(NewUser {
                handle: handle(i),
                email: Some(format!("{}@example.org", handle(i))),
                display_name: format!("User {i}"),
                org_role: if i == 0 {
                    "owner".into()
                } else {
                    String::new()
                },
                ..NewUser::default()
            })
            .unwrap();
        s.add_workspace_member(&ws, &u.id, if i == 0 { "owner" } else { "member" })
            .unwrap();
        ids.push(u.id);
    }
    let general = s
        .create_conversation(
            &ws,
            &ids[0],
            CreateConversation {
                kind: Some(ConversationKind::Channel),
                name: Some("general".into()),
                member_ids: ids[1..].to_vec(),
                ..Default::default()
            },
        )
        .unwrap()
        .value
        .id;
    s.set_general_channel(&ws, &general).unwrap();
    drop(s);
    (dir, general)
}

/// The webinar rows alone (P 9.5.5): one speaker to 500 attendee sessions.
/// `cargo test --test it -- --ignored perf::webinar` with `PARLA_PERF_BIN`;
/// `server:perf` does not run it, the full test has the same rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "performance: run with `mise run server:perf` or alone"]
async fn webinar_relay_performance() {
    let bin = std::env::var("PARLA_PERF_BIN")
        .unwrap_or_else(|_| env!("CARGO_BIN_EXE_parla-server").to_owned());
    let (dir, general) = tokio::task::spawn_blocking(|| seed_people(USERS))
        .await
        .unwrap();
    let (mut rows, mut notes) = (vec![], vec![]);
    relay::measure_webinar(&bin, dir.path(), &general, &mut rows, &mut notes).await;
    let mut md = String::from("| Measurement | Measured |\n|---|---|\n");
    for r in &rows {
        md.push_str(&format!("| {} | {} |\n", r.name, r.value));
    }
    for n in &notes {
        md.push_str(&format!("- {n}\n"));
    }
    println!("\n{md}");
}

/// The call media relay (spec 8.6.9, "Budgets for §12"): memory per session,
/// processor time per forwarded megabit and the latency the relay adds at the
/// 99th percentile, with synthetic media from in-process WebSocket clients.
///
/// The relay has no budget numbers yet (the spec asks for them to be
/// measured first), so these rows report and judge nothing. Payloads carry
/// a well-formed SFrame header and tag, the shape of an encrypted call; the
/// relay checks only that framing.
mod relay {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use bytes::Bytes;
    use futures_util::stream::{SplitSink, SplitStream};
    use futures_util::{SinkExt, StreamExt};
    use protobuf::Message as _;
    use protocol::StartCallResponse;
    use serde_json::json;
    use server_conformance::Settings;
    use server_conformance::ctx::Ctx;
    use tokio::net::TcpStream;
    use tokio_tungstenite::tungstenite::Message as Ws;
    use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
    use videocall_types::protos::media_packet::media_packet::MediaType;
    use videocall_types::protos::media_packet::{HeartbeatMetadata, MediaPacket};
    use videocall_types::protos::packet_wrapper::PacketWrapper;
    use videocall_types::protos::packet_wrapper::packet_wrapper::PacketType;

    use super::{Row, cpu_ms, pct, rss_kb, spawn_with, token, wait_serving};

    /// People in the large call: the default cap of a call.
    const PEOPLE: usize = 50;
    /// People in the small call.
    const SMALL: usize = 10;
    /// Cameras in the small call and in the large one (the default cap is 9).
    const SMALL_VIDEO: usize = 4;
    const LARGE_VIDEO: usize = 9;
    /// Opus at 20 ms frames.
    const AUDIO_EVERY: Duration = Duration::from_millis(20);
    const AUDIO_BYTES: usize = 120;
    /// About 1 Mbit/s of camera at 30 frames a second.
    const VIDEO_EVERY: Duration = Duration::from_micros(33_333);
    const VIDEO_BYTES: usize = 4_000;
    const TRAFFIC: Duration = Duration::from_secs(10);

    type Sink = SplitSink<WebSocketStream<MaybeTlsStream<TcpStream>>, Ws>;
    type Stream = SplitStream<WebSocketStream<MaybeTlsStream<TcpStream>>>;

    /// What the receivers saw during one phase.
    #[derive(Default)]
    struct Seen {
        bytes: AtomicU64,
        packets: AtomicU64,
        /// One-way latency of each timed media packet, microseconds.
        lat_us: Mutex<Vec<f64>>,
    }

    impl Seen {
        fn take(&self) -> (u64, u64, Vec<f64>) {
            (
                self.bytes.swap(0, Ordering::SeqCst),
                self.packets.swap(0, Ordering::SeqCst),
                std::mem::take(&mut *self.lat_us.lock().unwrap()),
            )
        }
    }

    struct Member {
        sink: Option<Sink>,
        reader: tokio::task::JoinHandle<()>,
    }

    impl Drop for Member {
        fn drop(&mut self) {
            self.reader.abort();
        }
    }

    fn now_us(epoch: Instant) -> u64 {
        epoch.elapsed().as_micros() as u64
    }

    /// A media packet as a client of an encrypted call sends it: an SFrame
    /// header (config byte 0: KID 0, CTR 0), the send time, padding, a tag.
    fn media(mt: MediaType, epoch: Instant, size: usize) -> Bytes {
        let mut data = Vec::with_capacity(size.max(1 + 8 + 16));
        data.push(0u8);
        data.extend_from_slice(&now_us(epoch).to_le_bytes());
        data.resize(size.max(1 + 8 + 16), 0xa5);
        packet(MediaPacket {
            media_type: mt.into(),
            data,
            ..Default::default()
        })
    }

    fn heartbeat(video: bool) -> Bytes {
        packet(MediaPacket {
            media_type: MediaType::HEARTBEAT.into(),
            heartbeat_metadata: Some(HeartbeatMetadata {
                video_enabled: video,
                ..Default::default()
            })
            .into(),
            ..Default::default()
        })
    }

    fn packet(m: MediaPacket) -> Bytes {
        PacketWrapper {
            packet_type: PacketType::MEDIA.into(),
            data: m.write_to_bytes().unwrap(),
            ..Default::default()
        }
        .write_to_bytes()
        .unwrap()
        .into()
    }

    /// Reads what the relay sends one session: counts every packet and
    /// times the media packets that carry a send time.
    async fn read(mut s: Stream, seen: Arc<Seen>, epoch: Instant) {
        while let Some(Ok(m)) = s.next().await {
            let Ws::Binary(b) = m else { continue };
            seen.bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
            seen.packets.fetch_add(1, Ordering::Relaxed);
            let Ok(w) = PacketWrapper::parse_from_bytes(&b) else {
                continue;
            };
            if w.packet_type.enum_value() != Ok(PacketType::MEDIA) {
                continue;
            }
            let Ok(mp) = MediaPacket::parse_from_bytes(&w.data) else {
                continue;
            };
            let kind = mp.media_type.enum_value();
            if (kind == Ok(MediaType::AUDIO) || kind == Ok(MediaType::VIDEO)) && mp.data.len() >= 9
            {
                let sent = u64::from_le_bytes(mp.data[1..9].try_into().unwrap());
                let lat = now_us(epoch).saturating_sub(sent) as f64;
                seen.lat_us.lock().unwrap().push(lat);
            }
        }
    }

    /// Joins the call as person `i` and opens a media session over WebSocket.
    async fn connect(ctx: &Ctx, i: usize, call: &str, seen: &Arc<Seen>, epoch: Instant) -> Member {
        let r = ctx
            .post(i, &ctx.w(&format!("/calls/{call}/join")), json!({}))
            .await
            .unwrap();
        assert_eq!(r.status, 200, "join: {}", r.text());
        let j: StartCallResponse = serde_json::from_slice(&r.body).unwrap();
        let t = j
            .join
            .transports
            .iter()
            .find(|t| t.kind == "websocket")
            .expect("a websocket transport");
        let (mut ws, _) = tokio_tungstenite::connect_async(&t.url)
            .await
            .expect("connect to the relay");
        ws.send(Ws::Text(t.ticket.clone().into())).await.unwrap();
        let (sink, stream) = ws.split();
        let reader = tokio::spawn(read(stream, seen.clone(), epoch));
        Member {
            sink: Some(sink),
            reader,
        }
    }

    /// Sends from every member for `dur`: audio from all of them, a camera
    /// from the first `video` ones, a heartbeat a second; returns the
    /// packets and bytes sent.
    async fn traffic(
        members: &mut [Member],
        video: usize,
        dur: Duration,
        epoch: Instant,
    ) -> (u64, u64) {
        let mut tasks = vec![];
        let count = members.len() as u32;
        for (k, m) in members.iter_mut().enumerate() {
            let mut sink = m.sink.take().unwrap();
            let camera = k < video;
            tasks.push(tokio::spawn(async move {
                let end = Instant::now() + dur;
                // Spread the senders over one audio interval.
                tokio::time::sleep(AUDIO_EVERY * k as u32 / count).await;
                let mut audio = tokio::time::interval(AUDIO_EVERY);
                let mut cam = tokio::time::interval(VIDEO_EVERY);
                let mut beat = tokio::time::interval(Duration::from_secs(1));
                for i in [&mut audio, &mut cam, &mut beat] {
                    i.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                }
                let (mut n, mut bytes) = (0u64, 0u64);
                while Instant::now() < end {
                    let p = tokio::select! {
                        _ = audio.tick() => media(MediaType::AUDIO, epoch, AUDIO_BYTES),
                        _ = cam.tick(), if camera => media(MediaType::VIDEO, epoch, VIDEO_BYTES),
                        _ = beat.tick() => heartbeat(camera),
                    };
                    bytes += p.len() as u64;
                    n += 1;
                    if sink.send(Ws::Binary(p)).await.is_err() {
                        break;
                    }
                }
                (sink, n, bytes)
            }));
        }
        let (mut n, mut bytes) = (0, 0);
        for (m, t) in members.iter_mut().zip(tasks) {
            let (sink, k, b) = t.await.unwrap();
            m.sink = Some(sink);
            n += k;
            bytes += b;
        }
        (n, bytes)
    }

    /// One sender, the others receive: the latency with no load.
    async fn probe(members: &mut [Member], epoch: Instant, packets: usize) {
        let sink = members[0].sink.as_mut().unwrap();
        let mut every = tokio::time::interval(AUDIO_EVERY);
        for _ in 0..packets {
            every.tick().await;
            sink.send(Ws::Binary(media(MediaType::AUDIO, epoch, AUDIO_BYTES)))
                .await
                .unwrap();
        }
    }

    struct Phase {
        sent_packets: u64,
        sent_bytes: u64,
        recv_packets: u64,
        recv_bytes: u64,
        cpu_ms: u64,
        lat: Vec<f64>,
        secs: f64,
    }

    impl Phase {
        fn mbit(&self) -> f64 {
            self.recv_bytes as f64 * 8.0 / 1e6
        }
        fn describe(&self, receivers_per_packet: f64) -> String {
            let expected = self.sent_packets as f64 * receivers_per_packet;
            let loss = 100.0 * (1.0 - self.recv_packets as f64 / expected.max(1.0));
            format!(
                "{:.2} ms CPU per forwarded Mbit ({:.0} Mbit/s forwarded, {:.0} Mbit/s in, {} ms CPU over {:.1} s = {:.0} % of one core; {:.2} % of expected packets missing)",
                self.cpu_ms as f64 / self.mbit().max(1e-9),
                self.mbit() / self.secs,
                self.sent_bytes as f64 * 8.0 / 1e6 / self.secs,
                self.cpu_ms,
                self.secs,
                self.cpu_ms as f64 / 10.0 / self.secs,
                loss.max(0.0),
            )
        }
    }

    fn latency(lat: &mut [f64]) -> String {
        format!(
            "p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms ({} packets)",
            pct(lat, 0.5) / 1e3,
            pct(lat, 0.99) / 1e3,
            pct(lat, 1.0) / 1e3,
            lat.len()
        )
    }

    async fn run_phase(
        members: &mut [Member],
        video: usize,
        seen: &Seen,
        pid: u32,
        epoch: Instant,
    ) -> Phase {
        seen.take();
        let c0 = cpu_ms(pid);
        let t0 = Instant::now();
        let (sent_packets, sent_bytes) = traffic(members, video, TRAFFIC, epoch).await;
        // What is still in flight arrives.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let secs = t0.elapsed().as_secs_f64() - 0.3;
        let cpu = cpu_ms(pid).saturating_sub(c0);
        let (recv_bytes, recv_packets, lat) = seen.take();
        Phase {
            sent_packets,
            sent_bytes,
            recv_packets,
            recv_bytes,
            cpu_ms: cpu,
            lat,
            secs,
        }
    }

    /// Attendees of the webinar row: the default `media.webinar_attendees`.
    pub const ATTENDEES: usize = 500;

    /// One speaker (a microphone and a camera) to 500 attendee sessions of a
    /// webinar (P 9.5.5): memory per attendee session, packets and megabits
    /// forwarded a second, CPU, and the latency at the attendees.
    pub async fn measure_webinar(
        bin: &str,
        data: &std::path::Path,
        general: &str,
        rows: &mut Vec<Row>,
        notes: &mut Vec<String>,
    ) {
        let mut server = spawn_with(bin, data, &[("PARLA_SERVER_MEDIA_RELAY", "true")]);
        wait_serving(&mut server);
        let pid = server.child.id();
        let base = format!("http://{}", server.addr);
        let tokens: Vec<String> = (0..=ATTENDEES).map(token).collect();
        let ctx = Ctx::init(&Settings::new(&base, tokens)).await.expect("ctx");
        let epoch = Instant::now();
        let seen = Arc::new(Seen::default());
        let r = ctx
            .post(
                0,
                &ctx.w(&format!("/conversations/{general}/calls")),
                json!({ "webinar": {} }),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 201, "start a webinar: {}", r.text());
        let started: StartCallResponse = serde_json::from_slice(&r.body).unwrap();
        let call = started.call.id.clone();
        // The speaker's own session: it receives nothing from the audience.
        let speaker_seen = Arc::new(Seen::default());
        let t = started
            .join
            .transports
            .iter()
            .find(|t| t.kind == "websocket")
            .unwrap();
        let (mut ws, _) = tokio_tungstenite::connect_async(&t.url).await.unwrap();
        ws.send(Ws::Text(t.ticket.clone().into())).await.unwrap();
        let (sink, stream) = ws.split();
        let speaker_reader = tokio::spawn(read(stream, speaker_seen.clone(), epoch));
        let mut speaker = vec![Member {
            sink: Some(sink),
            reader: speaker_reader,
        }];
        tokio::time::sleep(Duration::from_secs(1)).await;
        let rss0 = rss_kb(pid);
        let joins = Instant::now();
        let mut audience = vec![];
        for i in 1..=ATTENDEES {
            audience.push(connect(&ctx, i, &call, &seen, epoch).await);
        }
        let join_s = joins.elapsed().as_secs_f64();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let rss1 = rss_kb(pid);
        let c0 = cpu_ms(pid);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let idle_cpu = cpu_ms(pid).saturating_sub(c0);
        seen.take();
        rows.push(Row {
            name: "Webinar relay: memory per attendee session (500 WebSocket sessions, no traffic)",
            value: format!(
                "{:.1} KB (RSS {:.1} MB before, {:.1} MB with 500; 500 joins in {:.1} s)",
                rss1.saturating_sub(rss0) as f64 / ATTENDEES as f64,
                rss0 as f64 / 1024.0,
                rss1 as f64 / 1024.0,
                join_s
            ),
            budget: "to be set from this measurement (P 9.5.5)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Webinar relay: idle CPU over 5 s, 501 sessions open",
            value: format!("{idle_cpu} ms of CPU time"),
            budget: "no budget (no timer but one access check a minute per session)".into(),
            ok: None,
        });
        // A full interval: every session's access is checked again once.
        let c0 = cpu_ms(pid);
        tokio::time::sleep(Duration::from_secs(60)).await;
        let idle_cpu = cpu_ms(pid).saturating_sub(c0);
        rows.push(Row {
            name: "Webinar relay: idle CPU over 60 s, 501 sessions open (one access check each)",
            value: format!("{idle_cpu} ms of CPU time"),
            budget: "<= 60 ms (as an event socket: 120 ms for 1 000)".into(),
            ok: Some(idle_cpu <= 60),
        });
        // One speaker, a microphone and a camera, for ten seconds.
        let c0 = cpu_ms(pid);
        let t0 = Instant::now();
        let (sent_packets, sent_bytes) = traffic(&mut speaker, 1, TRAFFIC, epoch).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let secs = t0.elapsed().as_secs_f64() - 0.5;
        let cpu = cpu_ms(pid).saturating_sub(c0);
        let rss2 = rss_kb(pid);
        let (recv_bytes, recv_packets, mut lat) = seen.take();
        let (_, from_audience, _) = speaker_seen.take();
        let expected = sent_packets as f64 * ATTENDEES as f64;
        let loss = 100.0 * (1.0 - recv_packets as f64 / expected.max(1.0));
        let mbit = recv_bytes as f64 * 8.0 / 1e6;
        rows.push(Row {
            name: "Webinar relay: one speaker (microphone and camera) to 500 attendees (10 s)",
            value: format!(
                "{:.0} packets/s forwarded ({:.0} Mbit/s out, {:.2} Mbit/s in); {} ms CPU = {:.0} % of one core, {:.2} ms per forwarded Mbit; {:.2} % of expected packets missing; RSS {:.1} MB",
                recv_packets as f64 / secs,
                mbit / secs,
                sent_bytes as f64 * 8.0 / 1e6 / secs,
                cpu,
                cpu as f64 / 10.0 / secs,
                cpu as f64 / mbit.max(1e-9),
                loss.max(0.0),
                rss2 as f64 / 1024.0
            ),
            budget: "to be set from this measurement (P 9.5.5)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Webinar relay: one-way latency at the attendees under that load",
            value: latency(&mut lat),
            budget: "to be set from this measurement (P 9.5.5)".into(),
            ok: None,
        });
        notes.push(format!(
            "Webinar relay: a webinar in #general, the owner speaking and {ATTENDEES} members joined as attendees, one WebSocket session each from this process; the speaker sends audio {AUDIO_BYTES} B every {} ms, camera {VIDEO_BYTES} B at 30 frames/s and a heartbeat a second; the speaker's session received {from_audience} packets meanwhile (attendees send nothing).",
            AUDIO_EVERY.as_millis()
        ));
        drop(audience);
        drop(speaker);
        drop(ctx);
        drop(server);
    }

    pub async fn measure(
        bin: &str,
        data: &std::path::Path,
        general: &str,
        rows: &mut Vec<Row>,
        notes: &mut Vec<String>,
    ) {
        let mut server = spawn_with(bin, data, &[("PARLA_SERVER_MEDIA_RELAY", "true")]);
        wait_serving(&mut server);
        let pid = server.child.id();
        let base = format!("http://{}", server.addr);
        let tokens: Vec<String> = (0..PEOPLE).map(token).collect();
        let ctx = Ctx::init(&Settings::new(&base, tokens)).await.expect("ctx");
        let epoch = Instant::now();
        let seen = Arc::new(Seen::default());

        let r = ctx
            .post(
                0,
                &ctx.w(&format!("/conversations/{general}/calls")),
                json!({}),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 201, "start a call: {}", r.text());
        let started: StartCallResponse = serde_json::from_slice(&r.body).unwrap();
        let call = started.call.id;
        tokio::time::sleep(Duration::from_secs(1)).await;

        // ---- memory per session: 50 sessions, no traffic
        let rss0 = rss_kb(pid);
        let mut members = vec![];
        for i in 0..PEOPLE {
            members.push(connect(&ctx, i, &call, &seen, epoch).await);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let rss50 = rss_kb(pid);
        let c0 = cpu_ms(pid);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let idle_cpu = cpu_ms(pid).saturating_sub(c0);
        rows.push(Row {
            name: "Relay: memory per media session (50 WebSocket sessions in one call, no traffic)",
            value: format!(
                "{:.1} KB (RSS {:.1} MB before, {:.1} MB with 50 sessions)",
                rss50.saturating_sub(rss0) as f64 / PEOPLE as f64,
                rss0 as f64 / 1024.0,
                rss50 as f64 / 1024.0
            ),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Relay: idle CPU over 5 s, 50 media sessions open, no packets",
            value: format!("{idle_cpu} ms of CPU time"),
            budget: "no budget (no timer but one access check a minute per session)".into(),
            ok: None,
        });

        // ---- the small call: 10 people
        drop(members.split_off(SMALL));
        tokio::time::sleep(Duration::from_secs(1)).await;
        seen.take();
        probe(&mut members, epoch, 250).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (_, _, mut quiet) = seen.take();
        rows.push(Row {
            name: "Relay: one-way latency, sender to receiver through the relay, no load (1 sender, 9 receivers, 250 audio packets)",
            value: latency(&mut quiet),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });
        let mut small = run_phase(&mut members, SMALL_VIDEO, &seen, pid, epoch).await;
        rows.push(Row {
            name: "Relay: CPU per forwarded megabit, 10 people, 10 microphones, 4 cameras (10 s)",
            value: small.describe((SMALL - 1) as f64),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Relay: one-way latency under that load",
            value: latency(&mut small.lat),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });

        // ---- the large call: 50 people
        for i in SMALL..PEOPLE {
            members.push(connect(&ctx, i, &call, &seen, epoch).await);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut large = run_phase(&mut members, LARGE_VIDEO, &seen, pid, epoch).await;
        let rss_load = rss_kb(pid);
        rows.push(Row {
            name: "Relay: CPU per forwarded megabit, 50 people, 50 microphones, 9 cameras (10 s)",
            value: large.describe((PEOPLE - 1) as f64),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Relay: one-way latency under that load",
            value: latency(&mut large.lat),
            budget: "to be set from this measurement (S 8.6.9)".into(),
            ok: None,
        });
        rows.push(Row {
            name: "Relay: RSS after the 50-person load",
            value: format!("{:.1} MB", rss_load as f64 / 1024.0),
            budget: "no budget".into(),
            ok: None,
        });
        notes.push(format!(
            "Relay: one WebSocket session per person, all from 127.0.0.1 (one address bucket: {} kbit/s per sender, 10 senders' worth per address); audio {AUDIO_BYTES} B every {} ms, camera {VIDEO_BYTES} B at 30 frames/s, a heartbeat a second; payloads framed as SFrame (the relay's header check). Latency is send call to parsed packet inside this debug test process, so it includes both clients' work and is an upper bound of what the relay adds; \"missing\" counts packets the relay dropped (queue or rate) or still in flight.",
            2_500,
            AUDIO_EVERY.as_millis()
        ));
        drop(members);
        // Everyone leaves, so the call ends: the webinar rows start one in the
        // same channel of the same database, which an open call refuses.
        for i in 0..PEOPLE {
            let r = ctx
                .post(i, &ctx.w(&format!("/calls/{call}/leave")), json!({}))
                .await
                .unwrap();
            assert!(r.status < 300, "leave: {} {}", r.status, r.text());
        }
        drop(ctx);
        drop(server);
    }
}
