//! Text extraction from files in a child process: the hidden subcommand, the
//! budget, memory and process limits, crashes and shutdowns, the reading
//! marker, the narrow environment and sandbox of the child, and the job class
//! of text extraction.

use test_support as common;

use common::auth::clock;
use common::convs_people::T0;
use common::http::TestServer;
use common::waits::{until_holds, until_holds_within_a_minute};
use futures_util::future::BoxFuture;
use parla_server::extract::isolate::{
    ChildEnd, ChildProcess, Extractor, InProcessText, clamp_limit, set_shutting_down,
};
use parla_server::extract::{Extracted, Skip};
use parla_server::store::{TextOutcome, sql};
use serde_json::json;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

fn bin() -> std::path::PathBuf {
    env!("CARGO_BIN_EXE_parla-server").into()
}

/// A child with a generous budget: starting a freshly built binary can take a
/// while on a loaded machine, and these tests are not about the budget.
fn child() -> ChildProcess {
    ChildProcess::new(bin()).with_budget(Duration::from_secs(120))
}

/// A PDF whose one object stream lists `members` ids that all point at the
/// same offset, where a big array starts.
fn hostile_pdf(members: usize, array_bytes: usize) -> Vec<u8> {
    let mut header = String::new();
    for k in 0..members {
        header.push_str(&format!("{} 0 ", 100 + k));
    }
    let mut body = header.clone().into_bytes();
    body.push(b'[');
    body.extend(std::iter::repeat_n(*b"0 ", array_bytes / 2).flatten());
    body.push(b']');
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    enc.write_all(&body).unwrap();
    let packed = enc.finish().unwrap();
    let mut out = b"%PDF-1.5\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>endobj\n".to_vec();
    out.extend_from_slice(
        format!(
            "4 0 obj<</Type/Obj#53tm/N {members}/First {}/Filter/FlateDecode/Length {}>>\nstream\n",
            header.len(),
            packed.len()
        )
        .as_bytes(),
    );
    out.extend_from_slice(&packed);
    out.extend_from_slice(b"\nendstream\nendobj\ntrailer<</Root 1 0 R/Size 5>>\n%%EOF");
    out
}

#[test]
fn the_hidden_subcommand_reads_stdin_and_prints_one_document() {
    let mut c = Command::new(bin())
        .args(["extract-child"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin
        .take()
        .unwrap()
        .write_all(b"{\"mime\":\"text/plain\",\"name\":\"a.txt\"}\n  kakapo \n parrot ")
        .unwrap();
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success());
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["text"], "kakapo parrot");
    // It is not advertised.
    let help = Command::new(bin()).arg("--help").output().unwrap();
    assert!(!String::from_utf8_lossy(&help.stdout).contains("extract-child"));
}

#[tokio::test]
async fn the_child_reads_a_small_file_and_reports_skips() {
    let c = child();
    let got = c
        .extract(
            b"quokka notes".to_vec(),
            "text/plain".into(),
            "a.txt".into(),
        )
        .await
        .unwrap();
    assert_eq!(got.text, "quokka notes");
    // Not text: a skip, not a crash.
    let skip = c
        .extract(vec![0, 1, 2, 3], "image/gif".into(), "a.gif".into())
        .await;
    assert_eq!(skip, Err(Skip::Unsupported));
}

#[tokio::test]
async fn the_child_refuses_the_hostile_pdf_without_dying() {
    let big = hostile_pdf(1000, 3_900_000);
    let c = child();
    match c.run(&big, "application/pdf", "a.pdf").await {
        ChildEnd::Done(Err(Skip::Bomb)) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(
        c.extract(big, "application/pdf".into(), "a.pdf".into())
            .await,
        Err(Skip::Bomb)
    );
}

/// A child that runs into `kind`; only the faults that never end by
/// themselves get a short budget (starting a process can take a while).
fn faulty(kind: &str) -> ChildProcess {
    let budget = if matches!(kind, "spin" | "hang") {
        Duration::from_millis(400)
    } else {
        Duration::from_secs(30)
    };
    child()
        .with_budget(budget)
        .with_env("PARLA_EXTRACT_FAULT", kind)
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test]
async fn a_child_that_spins_or_hangs_is_killed_at_the_budget() {
    for kind in ["spin", "hang"] {
        let c = faulty(kind);
        match c.run(b"x", "text/plain", "a.txt").await {
            ChildEnd::Timeout { pid: Some(pid) } => {
                assert!(!alive(pid), "{kind}: the child is gone");
            }
            other => panic!("{kind}: {other:?}"),
        }
        assert_eq!(
            c.extract(b"x".to_vec(), "text/plain".into(), "a.txt".into())
                .await,
            Err(Skip::Stopped),
            "{kind}"
        );
    }
}

#[tokio::test]
async fn a_child_that_runs_out_of_memory_or_aborts_is_not_indexable() {
    // Asks for three times the address-space limit. Where the limit holds
    // (Linux) the allocator fails and the child ends by a signal; elsewhere
    // nothing is used and the child ends without a result. Either way: not
    // indexable, and the parent is untouched.
    let c = faulty("alloc");
    let end = c.run(b"x", "text/plain", "a.txt").await;
    if cfg!(target_os = "linux") {
        assert!(matches!(end, ChildEnd::Signal(_)), "{end:?}");
    } else {
        assert!(!matches!(end, ChildEnd::Done(_)), "{end:?}");
    }
    assert_eq!(
        c.extract(b"x".to_vec(), "text/plain".into(), "a.txt".into())
            .await,
        Err(Skip::Crashed)
    );
    let a = faulty("abort");
    assert!(matches!(
        a.run(b"x", "text/plain", "a.txt").await,
        ChildEnd::Signal(_)
    ));
}

#[tokio::test]
async fn bad_exits_and_unbounded_or_unusable_output_are_not_indexable() {
    let e = faulty("exit3");
    let end = e.run(b"x", "text/plain", "a.txt").await;
    assert!(matches!(end, ChildEnd::Exit(3)), "{end:?}");
    let f = faulty("flood");
    assert!(matches!(
        f.run(b"x", "text/plain", "a.txt").await,
        ChildEnd::TooMuchOutput
    ));
    let g = faulty("garbage");
    assert!(matches!(
        g.run(b"x", "text/plain", "a.txt").await,
        ChildEnd::BadOutput
    ));
    for k in ["exit3", "flood", "garbage"] {
        assert_eq!(
            faulty(k)
                .extract(b"x".to_vec(), "text/plain".into(), "a.txt".into())
                .await,
            Err(Skip::Crashed),
            "{k}"
        );
    }
}

#[tokio::test]
async fn a_missing_binary_is_retried_not_marked() {
    let c = ChildProcess::new("/nonexistent/parla-server".into());
    assert_eq!(
        c.extract(b"x".to_vec(), "text/plain".into(), "a.txt".into())
            .await,
        Err(Skip::Retry)
    );
}

/// Stands in for a reader that takes the process down: panics (the task of the
/// job dies and its lease lapses, as it would with the process) on the first
/// `crash` calls.
struct Crashing {
    calls: Arc<AtomicU32>,
    crash: u32,
}

impl Extractor for Crashing {
    fn extract(
        &self,
        _bytes: Vec<u8>,
        _mime: String,
        _name: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let crash = self.crash;
        Box::pin(async move {
            assert!(n > crash, "simulated crash of the reader");
            Ok(Extracted {
                text: "finally read".into(),
                pages: None,
            })
        })
    }
}

#[tokio::test]
async fn a_file_that_kills_the_reader_is_tried_once_more_then_marked_not_indexable() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let calls = Arc::new(AtomicU32::new(0));
    srv.state.jobs.set_extractor(Arc::new(Crashing {
        calls: calls.clone(),
        crash: 99,
    }));
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a
        .upload("killer.txt", "text/plain", b"killerword".to_vec())
        .await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let st = srv.storage();
    let state = || sql(&*st).file_text_state(&f.id).unwrap();
    // First attempt: the reader dies; the marker was committed before it ran.
    until_holds("the first attempt", || calls.load(Ordering::SeqCst) == 1).await;
    until_holds("the marker", || state().is_some()).await;
    assert_eq!(state(), Some(("reading".into(), 1)));
    // The lease lapses; the second attempt is the one retry.
    srv.advance(&clk, 61);
    until_holds("the second attempt", || calls.load(Ordering::SeqCst) == 2).await;
    until_holds("the second marker", || {
        state() == Some(("reading".into(), 2))
    })
    .await;
    // The third start finds two tries: not indexable, the reader is not run.
    srv.advance(&clk, 61);
    until_holds("giving up", || state().is_some_and(|s| s.0 == "none")).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    until_holds("the queue to empty", || {
        sql(&*st).jobs_of_kind("file_text").unwrap() == 0
    })
    .await;
    // The hourly backfill does not queue it again.
    srv.advance(&clk, 3700);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(sql(&*st).jobs_of_kind("file_text").unwrap(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let r = a
        .search_resp("files", "q=killerword")
        .await
        .expect(200)
        .json();
    assert!(r["items"].as_array().unwrap().is_empty());
    let _ = T0;
}

#[tokio::test]
async fn a_reading_marker_is_committed_before_the_reader_runs_and_cleared_by_a_result() {
    type Seen = Arc<std::sync::Mutex<Vec<Option<(String, u32)>>>>;
    struct Peek {
        seen: Seen,
        st: Arc<dyn parla_server::store::Storage>,
    }
    impl Extractor for Peek {
        fn extract(
            &self,
            _b: Vec<u8>,
            _m: String,
            name: String,
        ) -> BoxFuture<'static, Result<Extracted, Skip>> {
            let (seen, st) = (self.seen.clone(), self.st.clone());
            Box::pin(async move {
                // Which file is being read: the only one with a marker.
                let f = sql(&*st).file_text_any_reading().unwrap();
                seen.lock()
                    .unwrap()
                    .push(f.and_then(|id| sql(&*st).file_text_state(&id).unwrap()));
                Ok(Extracted {
                    text: format!("peeked {name}"),
                    pages: None,
                })
            })
        }
    }
    let srv = TestServer::start().await;
    let seen = Arc::new(std::sync::Mutex::new(vec![]));
    srv.state.jobs.set_extractor(Arc::new(Peek {
        seen: seen.clone(),
        st: srv.storage(),
    }));
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a.upload("peek.txt", "text/plain", b"x".to_vec()).await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let st = srv.storage();
    until_holds("the result", || {
        sql(&*st)
            .file_text_state(&f.id)
            .unwrap()
            .is_some_and(|s| s.0 == "indexed")
    })
    .await;
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![Some(("reading".to_string(), 1))]
    );
}

#[test]
fn file_text_jobs_have_their_own_class_with_one_slot() {
    use parla_server::services::jobs::JobClass;
    assert_eq!(JobClass::of("file_text"), JobClass::Text);
    assert_eq!(JobClass::Text.concurrency(), 1);
    assert_eq!(JobClass::Text.name(), "text");
    assert_eq!(JobClass::from_name("text"), Some(JobClass::Text));
    for k in ["export", "wf_run", "wf_schedule"] {
        assert_eq!(JobClass::of(k), JobClass::Heavy, "{k}");
    }
    assert!(parla_server_ext::JOB_CLASSES.contains(&"text"));
}

#[tokio::test]
async fn a_burst_of_uploads_does_not_hold_an_export() {
    use std::sync::atomic::AtomicBool;
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let release = Arc::new(tokio::sync::Notify::new());
    let reading = Arc::new(AtomicU32::new(0));
    let export_ran = Arc::new(AtomicBool::new(false));
    {
        let (release, reading, export_ran) = (release.clone(), reading.clone(), export_ran.clone());
        srv.state.jobs.set_probe(Arc::new(move |k: &str| {
            let hold = k == "file_text";
            if k == "export" {
                export_ran.store(true, Ordering::SeqCst);
            }
            let (release, reading) = (release.clone(), reading.clone());
            Box::pin(async move {
                if hold {
                    reading.fetch_add(1, Ordering::SeqCst);
                    release.notified().await;
                }
            })
        }));
    }
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    for n in 0..4 {
        let f = a
            .upload(
                &format!("burst{n}.txt"),
                "text/plain",
                format!("burst {n}").into_bytes(),
            )
            .await;
        a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    }
    until_holds("a file to be read", || reading.load(Ordering::SeqCst) >= 1).await;
    // An export arrives while the burst is being read.
    sql(&*srv.storage())
        .enqueue_job("export", T0 - 5, &serde_json::json!({"id": "x_none"}), None)
        .unwrap();
    srv.state.wake_timers();
    until_holds("the export to start", || export_ran.load(Ordering::SeqCst)).await;
    // And only one file is read at a time.
    assert_eq!(reading.load(Ordering::SeqCst), 1);
    release.notify_waiters();
}

fn faulty_with_long_budget(kind: &str) -> ChildProcess {
    ChildProcess::new(bin())
        .with_budget(Duration::from_secs(60))
        .with_env("PARLA_EXTRACT_FAULT", kind)
}

async fn read_with(c: &ChildProcess) -> Result<Extracted, Skip> {
    c.extract(b"x".to_vec(), "text/plain".into(), "a.txt".into())
        .await
}

#[tokio::test]
async fn a_child_stopped_by_a_shutdown_signal_is_retried_not_marked() {
    for k in ["sigterm", "sigint", "sighup"] {
        assert_eq!(
            read_with(&faulty_with_long_budget(k)).await,
            Err(Skip::Retry),
            "{k}"
        );
    }
    // The system's own limits and real faults still count against the file.
    for k in ["sigkill", "sigsegv", "sigxcpu", "abort"] {
        assert_eq!(
            read_with(&faulty_with_long_budget(k)).await,
            Err(Skip::Crashed),
            "{k}"
        );
    }
}

#[tokio::test]
async fn while_the_process_shuts_down_a_bad_end_is_retried() {
    set_shutting_down(true);
    let r = read_with(&faulty_with_long_budget("exit3")).await;
    set_shutting_down(false);
    assert_eq!(r, Err(Skip::Retry));
    assert_eq!(
        read_with(&faulty_with_long_budget("exit3")).await,
        Err(Skip::Crashed)
    );
}

/// Never finishes: the file stays marked as being read.
struct Stuck;

impl Extractor for Stuck {
    fn extract(
        &self,
        _b: Vec<u8>,
        _m: String,
        _n: String,
    ) -> BoxFuture<'static, Result<Extracted, Skip>> {
        Box::pin(std::future::pending())
    }
}

#[tokio::test]
async fn a_marker_left_by_a_graceful_shutdown_does_not_count() {
    let mut srv = TestServer::start().await;
    srv.state.jobs.set_extractor(Arc::new(Stuck));
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a.upload("held.txt", "text/plain", b"held".to_vec()).await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let st = srv.storage();
    until_holds_within_a_minute("the marker", || {
        sql(&*st).file_text_state(&f.id).unwrap().is_some()
    })
    .await;
    srv.stop().await;
    assert_eq!(sql(&*st).file_text_state(&f.id).unwrap(), None);
}

async fn inspect(extra_env: &[(&str, &str)]) -> serde_json::Value {
    let mut c = faulty_with_long_budget("inspect");
    for (k, v) in extra_env {
        c = c.with_env(k, v);
    }
    match c.run(b"x", "text/plain", "a.txt").await {
        ChildEnd::Done(Ok(x)) => serde_json::from_str(&x.text).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_child_gets_the_name_on_stdin_and_a_narrow_environment() {
    let v = inspect(&[]).await;
    // Nothing about the file is on the command line.
    let args = v["args"].as_array().unwrap();
    assert_eq!(args.len(), 2, "{v}");
    assert_eq!(args[1], "extract-child");
    assert_eq!(v["cwd"], "/");
    assert!(v["nofile"].as_u64().unwrap() <= 8, "{v}");
    assert_eq!(v["session_leader"], true, "{v}");
}

#[tokio::test]
async fn a_hostile_name_and_type_survive_the_trip_on_stdin() {
    let c = ChildProcess::new(bin()).with_budget(Duration::from_secs(60));
    let name = "a\nb \"c\" --mime=x\u{1F600}.txt".to_owned();
    let got = c
        .extract(b"plain words".to_vec(), "text/plain".into(), name)
        .await
        .unwrap();
    assert_eq!(got.text, "plain words");
}

#[tokio::test]
async fn where_the_sandbox_is_enforced_the_child_cannot_open_files() {
    let dir = std::env::temp_dir().join(format!("parla_probe_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let probe = dir.join("secret.txt");
    std::fs::write(&probe, b"secret").unwrap();
    let v = inspect(&[("PARLA_PROBE_FILE", probe.to_str().unwrap())]).await;
    let _ = std::fs::remove_dir_all(&dir);
    if v["sandbox"] == "enforced" {
        assert_eq!(v["probe_readable"], false, "{v}");
    } else {
        // An old kernel or another system: the child runs without it.
        assert!(
            matches!(v["sandbox"].as_str(), Some("unavailable" | "none")),
            "{v}"
        );
    }
    #[cfg(target_os = "linux")]
    assert_ne!(v["sandbox"], "none", "{v}");
}

#[tokio::test]
async fn beginning_a_reading_checks_the_switch() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    a.patch_settings(&json!({ "file_content_search": false }))
        .await
        .expect(200);
    let general = a.conversation("general").await.id;
    let f = a
        .upload("late.txt", "text/plain", b"latewordx".to_vec())
        .await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let st = srv.storage();
    // The job found its target before the switch went off, and begins now.
    sql(&*st).file_text_begin(&f.id).unwrap();
    assert_eq!(sql(&*st).file_text_state(&f.id).unwrap(), None);
    // Switched back on, the file is read like any other.
    a.patch_settings(&json!({ "file_content_search": true }))
        .await
        .expect(200);
    until_holds_within_a_minute("the file to be read", || {
        sql(&*st)
            .file_text_state(&f.id)
            .unwrap()
            .is_some_and(|s| s.0 == "indexed")
    })
    .await;
}

#[tokio::test]
async fn recording_with_the_switch_off_removes_its_own_marker() {
    let srv = TestServer::start().await;
    srv.state.jobs.set_extractor(Arc::new(Stuck));
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a.upload("held.txt", "text/plain", b"held".to_vec()).await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let st = srv.storage();
    until_holds_within_a_minute("the marker", || {
        sql(&*st).file_text_state(&f.id).unwrap().is_some()
    })
    .await;
    a.patch_settings(&json!({ "file_content_search": false }))
        .await
        .expect(200);
    sql(&*st)
        .file_text_record(&f.id, &TextOutcome::NotIndexable)
        .unwrap();
    assert_eq!(sql(&*st).file_text_state(&f.id).unwrap(), None);
}

#[test]
fn a_limit_is_lowered_to_the_hard_limit_not_given_up() {
    assert_eq!(clamp_limit(100, Some(40)), 40);
    assert_eq!(clamp_limit(100, Some(400)), 100);
    assert_eq!(clamp_limit(100, None), 100);
}

#[tokio::test]
async fn the_text_only_extractor_never_parses_binary_formats() {
    let e = InProcessText;
    let ok = e
        .extract(b"kakapo".to_vec(), "text/plain".into(), "a.txt".into())
        .await
        .unwrap();
    assert_eq!(ok.text, "kakapo");
    let pdf = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF".to_vec();
    assert_eq!(
        e.extract(pdf, "application/pdf".into(), "a.pdf".into())
            .await,
        Err(Skip::Unsupported)
    );
    let zip = b"PK\x03\x04 not really a zip".to_vec();
    assert_eq!(
        e.extract(zip, "application/zip".into(), "a.zip".into())
            .await,
        Err(Skip::Unsupported)
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn where_no_address_space_limit_exists_the_parent_watches_resident_memory() {
    let c = ChildProcess::new(bin())
        .with_budget(Duration::from_secs(30))
        .with_env("PARLA_EXTRACT_FAULT", "touch")
        .with_rss_cap(200 * 1024 * 1024);
    let end = c.run(b"x", "text/plain", "a.txt").await;
    assert!(matches!(end, ChildEnd::OverMemory), "{end:?}");
}

fn probed_faulty_child(
    kind: &str,
    probe: &std::path::Path,
) -> parla_server::extract::isolate::ChildProcess {
    parla_server::extract::isolate::ChildProcess::new(env!("CARGO_BIN_EXE_parla-server").into())
        .with_budget(std::time::Duration::from_secs(60))
        .with_env("PARLA_EXTRACT_FAULT", kind)
        .with_env("PARLA_PROBE_FILE", &probe.display().to_string())
}

/// Whether the process runs (a zombie, waiting for whoever should reap it,
/// does not).
#[cfg(unix)]
fn running_not_zombie(pid: i32) -> bool {
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

#[cfg(unix)]
#[tokio::test]
async fn processes_the_child_started_die_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("kid");
    let end = probed_faulty_child("orphan", &probe)
        .run(b"x", "text/plain", "a.txt")
        .await;
    let parla_server::extract::isolate::ChildEnd::Done(Ok(got)) = end else {
        panic!("{end:?}");
    };
    let pid: i32 = got.text.parse().unwrap();
    assert!(pid > 0);
    let mut gone = false;
    for _ in 0..400 {
        if !running_not_zombie(pid) {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    if !gone {
        let _ = rustix::process::kill_process(
            rustix::process::Pid::from_raw(pid).unwrap(),
            rustix::process::Signal::KILL,
        );
    }
    assert!(gone, "the grandchild outlived the child");
}

#[cfg(target_os = "macos")]
#[test]
fn the_watcher_measures_the_physical_footprint() {
    let before =
        parla_server::extract::isolate::watched_memory(std::process::id()).expect("a size");
    let held = vec![1u8; 96 * 1024 * 1024];
    let after = parla_server::extract::isolate::watched_memory(std::process::id()).expect("a size");
    assert!(held.iter().step_by(4096).all(|b| *b == 1));
    assert!(
        after >= before + 64 * 1024 * 1024,
        "footprint {before} -> {after}"
    );
}

fn faulty_child(kind: &str) -> parla_server::extract::isolate::ChildProcess {
    parla_server::extract::isolate::ChildProcess::new(env!("CARGO_BIN_EXE_parla-server").into())
        .with_budget(std::time::Duration::from_secs(60))
        .with_env("PARLA_EXTRACT_FAULT", kind)
}

/// Forked workers that each stay under the cap but together pass it end the
/// run as over memory, long before the budget.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_watcher_sums_the_whole_process_group() {
    let started = std::time::Instant::now();
    let end = faulty_child("forkhog")
        .with_rss_cap(120 * 1024 * 1024)
        .run(b"x", "text/plain", "a.txt")
        .await;
    assert!(
        matches!(end, parla_server::extract::isolate::ChildEnd::OverMemory),
        "{end:?}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

/// The group is killed before its leader is reaped, so a group id that was
/// reused is never signalled: the guard reports it has nothing left to kill
/// once the child has been dealt with.
#[cfg(unix)]
#[tokio::test]
async fn a_worker_left_behind_is_killed_with_the_leader_still_unreaped() {
    use parla_server::extract::isolate::ChildEnd;
    let end = faulty_child("orphan")
        .run(b"x", "text/plain", "a.txt")
        .await;
    let ChildEnd::Done(Ok(got)) = end else {
        panic!("{end:?}");
    };
    let pid: i32 = got.text.parse().unwrap();
    // The grandchild is gone (killed while the leader was still unreaped).
    for _ in 0..400 {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if stat.is_empty() || stat.starts_with('Z') {
            // The grandchild died before the leader was reaped: had the group
            // been signalled only after the reap, nothing could have killed
            // it (the id is gone with the leader), and it would outlive the
            // run. The order itself is kept by `mark_reaped` following the
            // group kill in `run`, and is not otherwise observable.
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the grandchild outlived the child");
}
