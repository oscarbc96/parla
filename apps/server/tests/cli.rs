//! The `parla-server` binary, run for real in temporary directories: init,
//! doctor, migrate, backup and restore, admin, and sign-in over HTTP.

use test_support as common;

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::auth::{Browser, auth_req, authorize_path};
use common::http::Client;
use serde_json::{Value, json};

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_parla-server"));
    c.env_clear();
    c
}

fn run(dir: &Path, args: &[&str]) -> Run {
    run_env(dir, args, &[])
}

fn run_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let o = bin()
        .current_dir(dir)
        .args(args)
        .envs(env.iter().copied())
        .output()
        .expect("run parla-server");
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A running server process; killed on drop.
struct Server {
    child: Child,
    pub base: String,
    logs: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(dir: &Path, env: &[(&str, &str)]) -> Self {
        let port = free_port();
        let addr = format!("127.0.0.1:{port}");
        let mut c = bin();
        c.current_dir(dir)
            .arg("serve")
            .env("PARLA_SERVER_ADDR", &addr)
            .env("PARLA_SERVER_DATA_DIR", dir.join("data"))
            .envs(env.iter().copied())
            .stderr(Stdio::piped())
            .stdout(Stdio::null());
        let mut child = c.spawn().expect("spawn serve");
        let logs: Arc<Mutex<Vec<String>>> = Arc::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (l2, stderr) = (logs.clone(), child.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if line.contains("listening") && !line.contains("metrics") {
                    let _ = tx.send(());
                }
                l2.lock().unwrap().push(line);
            }
        });
        rx.recv_timeout(Duration::from_secs(90))
            .unwrap_or_else(|_| {
                let _ = child.kill();
                panic!("server did not start: {:?}", logs.lock().unwrap());
            });
        Self {
            child,
            base: format!("http://{addr}"),
            logs,
        }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// SIGTERM, and wait for the exit status.
    fn terminate(&mut self) -> i32 {
        let _ = Command::new("kill")
            .args(["-TERM", &self.pid().to_string()])
            .status();
        self.child.wait().unwrap().code().unwrap_or(-1)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

const DEV: &[(&str, &str)] = &[(
    "PARLA_SERVER_DEV_TOKENS",
    "alice=tok-alice,bob=tok-bob,carol=tok-carol",
)];

// ---------------------------------------------------------------- init, doctor, config

#[test]
fn init_writes_a_commented_config_and_a_private_data_dir() {
    let d = tempfile::tempdir().unwrap();
    let r = run(d.path(), &["init", "--listen", "127.0.0.1:8099"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let cfg = d.path().join("parla-server.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    assert!(text.contains("listen = \"127.0.0.1:8099\""));
    assert!(
        text.contains("# Fetch link previews."),
        "keys are described"
    );
    assert_eq!(mode(&cfg), 0o600);
    let data = d.path().join("parla-data");
    assert!(data.is_dir());
    assert_eq!(mode(&data), 0o700);
    // It refuses to overwrite, and `--force` does.
    let again = run(d.path(), &["init"]);
    assert_eq!(again.code, 1);
    assert!(again.err.contains("--force"));
    assert_eq!(run(d.path(), &["init", "--force"]).code, 0);
    // The file it wrote passes the checks.
    assert_eq!(run(d.path(), &["config", "check"]).code, 0);
    let doc = run(d.path(), &["doctor"]);
    assert_eq!(doc.code, 0, "{}", doc.out);
    assert!(doc.out.contains("data dir permissions"));
}

#[test]
fn config_check_reports_unknown_keys_with_the_line() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("parla-server.toml"),
        "[server]\nlisten = \"127.0.0.1:1\"\nbogus = 1\n",
    )
    .unwrap();
    let r = run(d.path(), &["config", "check"]);
    assert_eq!(r.code, 2);
    assert!(
        r.err.contains("line 3") && r.err.contains("server.bogus"),
        "{}",
        r.err
    );
    // Any command that needs the configuration stops the same way.
    assert_eq!(run(d.path(), &["doctor"]).code, 2);
    // An explicit file and PARLA_SERVER_CONFIG are both honoured.
    let alt = d.path().join("alt.toml");
    std::fs::write(&alt, "[server]\nlisten = \"127.0.0.1:2\"\n").unwrap();
    assert_eq!(
        run(
            d.path(),
            &["--config", alt.to_str().unwrap(), "config", "check"]
        )
        .code,
        0
    );
    assert_eq!(
        run_env(
            d.path(),
            &["config", "check"],
            &[("PARLA_SERVER_CONFIG", alt.to_str().unwrap())]
        )
        .code,
        0
    );
}

#[test]
fn doctor_fails_on_a_bad_directory_database_or_url() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    // Missing directory: only a warning.
    assert_eq!(run_env(d.path(), &["doctor"], &env).code, 0);
    // Open to other users.
    std::fs::create_dir(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = run_env(d.path(), &["doctor"], &env);
    assert_eq!(r.code, 1, "{}", r.out);
    assert!(r.out.contains("FAIL") && r.out.contains("chmod 700"));
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(run_env(d.path(), &["doctor"], &env).code, 0);
    // A public URL that is plain http on a real host.
    let r = run_env(
        d.path(),
        &["doctor"],
        &[
            env[0],
            ("PARLA_SERVER_PUBLIC_URL", "http://chat.example.org"),
        ],
    );
    assert_eq!(r.code, 1);
    assert!(r.out.contains("public url"));
    let r = run_env(
        d.path(),
        &["doctor"],
        &[
            env[0],
            ("PARLA_SERVER_PUBLIC_URL", "https://chat.example.org/parla"),
        ],
    );
    assert_eq!(r.code, 0, "{}", r.out);
    // A damaged database.
    std::fs::write(data.join("org.db"), vec![0x42u8; 8192]).unwrap();
    let r = run_env(d.path(), &["doctor"], &env);
    assert_eq!(r.code, 1);
    assert!(r.out.contains("database"), "{}", r.out);
}

#[test]
fn doctor_warns_when_migrations_are_pending_and_fails_on_a_newer_database() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    assert_eq!(run_env(d.path(), &["migrate"], &env).code, 0);
    let db = data.join("org.db");
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("UPDATE schema_meta SET version = 0", []).unwrap();
    // Versions are tracked one by one, so forget them.
    c.execute("DELETE FROM schema_applied", []).unwrap();
    drop(c);
    let r = run_env(d.path(), &["doctor"], &env);
    assert_eq!(r.code, 0);
    assert!(r.out.contains("pending"), "{}", r.out);
    let c = rusqlite::Connection::open(&db).unwrap();
    c.execute("UPDATE schema_meta SET min_binary = 99", [])
        .unwrap();
    drop(c);
    let r = run_env(d.path(), &["doctor"], &env);
    assert_eq!(r.code, 1);
    assert!(r.out.contains("newer binary"));
}

#[test]
fn version_and_unknown_commands() {
    let d = tempfile::tempdir().unwrap();
    let v = run(d.path(), &["version"]);
    assert_eq!(v.code, 0);
    assert!(v.out.starts_with("parla-server "), "{}", v.out);
    assert_eq!(run(d.path(), &["no-such-command"]).code, 2);
    assert_eq!(run(d.path(), &["--help"]).code, 0);
}

// ---------------------------------------------------------------- migrate

#[test]
fn migrate_check_reports_and_migrate_applies() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    assert_eq!(
        run_env(d.path(), &["migrate", "--check"], &env).code,
        4,
        "no database yet"
    );
    let r = run_env(d.path(), &["migrate"], &env);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(run_env(d.path(), &["migrate", "--check"], &env).code, 0);
    // Pretend an older schema: pending, and `serve --no-migrate` refuses.
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    c.execute("UPDATE schema_meta SET version = 0", []).unwrap();
    // Versions are tracked one by one, so forget them.
    c.execute("DELETE FROM schema_applied", []).unwrap();
    drop(c);
    assert_eq!(run_env(d.path(), &["migrate", "--check"], &env).code, 4);
    let refused = run_env(d.path(), &["serve", "--no-migrate"], &env);
    assert_eq!(refused.code, 1);
    assert!(refused.err.contains("migration"), "{}", refused.err);
    // A database from a newer binary is refused outright.
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    c.execute("UPDATE schema_meta SET min_binary = 99", [])
        .unwrap();
    drop(c);
    assert_eq!(run_env(d.path(), &["migrate", "--check"], &env).code, 1);
    assert_eq!(run_env(d.path(), &["serve"], &env).code, 1);
}

#[test]
fn a_missing_lower_migration_is_pending_for_check_and_doctor() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    assert_eq!(run_env(d.path(), &["migrate"], &env).code, 0);
    // Two branches each added a migration; this database ran only the higher.
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    c.execute("DELETE FROM schema_applied WHERE version = 1", [])
        .unwrap();
    drop(c);
    let r = run_env(d.path(), &["migrate", "--check"], &env);
    assert_eq!(r.code, 4, "{}{}", r.out, r.err);
    assert!(r.out.contains("1 pending"), "{}", r.out);
    let r = run_env(d.path(), &["doctor"], &env);
    assert!(r.out.contains("1 pending"), "{}", r.out);
}

// ---------------------------------------------------------------- the lock

#[test]
fn a_running_server_holds_the_data_directory() {
    let d = tempfile::tempdir().unwrap();
    let s = Server::start(d.path(), DEV);
    std::fs::write(d.path().join("pw"), "a good long password 1\n").unwrap();
    let pw = d.path().join("pw");
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    let a = run_env(d.path(), &["admin", "list-users"], &env);
    assert_eq!(a.code, 1);
    assert!(a.err.contains("another parla-server process"), "{}", a.err);
    assert_eq!(run_env(d.path(), &["migrate"], &env).code, 1);
    assert_eq!(
        run_env(
            d.path(),
            &["restore", d.path().to_str().unwrap(), "--force"],
            &env
        )
        .code,
        1
    );
    let second = {
        let mut c = bin();
        c.current_dir(d.path())
            .arg("serve")
            .envs(env.iter().copied())
            .env("PARLA_SERVER_ADDR", "127.0.0.1:0");
        c.output().unwrap()
    };
    assert_eq!(second.status.code(), Some(1));
    let _ = (&s, pw);
}

// ---------------------------------------------------------------- admin

#[tokio::test(flavor = "multi_thread")]
async fn admin_create_owner_then_sign_in_over_http() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    let pw = d.path().join("pw");
    std::fs::write(&pw, "correct horse battery staple\n").unwrap();
    let r = run_env(
        d.path(),
        &[
            "admin",
            "create-owner",
            "--handle",
            "Owner",
            "--email",
            "owner@example.org",
            "--password-file",
            pw.to_str().unwrap(),
        ],
        &env,
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    // A weak password and a duplicate are refused.
    std::fs::write(d.path().join("weak"), "short\n").unwrap();
    let weak = run_env(
        d.path(),
        &[
            "admin",
            "reset-password",
            "owner",
            "--password-file",
            d.path().join("weak").to_str().unwrap(),
        ],
        &env,
    );
    assert_eq!(weak.code, 1);
    let list = run_env(d.path(), &["admin", "list-users"], &env);
    assert_eq!(list.code, 0);
    assert!(
        list.out.contains("owner\towner\tactive\towner@example.org"),
        "{}",
        list.out
    );

    let srv = Server::start(d.path(), &[]);
    let base = srv.base.clone();
    // The browser flow of a native client: authorise, sign in, consent, code, token.
    let req = auth_req();
    let mut b = Browser::at(&base);
    let p = b.get(&authorize_path(&req)).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "owner@example.org"),
                ("password", "correct horse battery staple"),
            ],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let q = common::auth::query_of(&p.location());
    let tok: Value = reqwest::Client::new()
        .post(format!("{base}/oauth/token"))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", "parla-desktop"),
            ("code", q["code"].as_str()),
            ("code_verifier", req.pkce.verifier.as_str()),
            ("redirect_uri", req.redirect.as_str()),
        ])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let access = tok["access_token"]
        .as_str()
        .expect("access token")
        .to_owned();
    let me = Client::new(&base, &access).await;
    let s: Value = me.get("/v1/session").await.json();
    assert_eq!(s["user"]["handle"], "owner");
    assert_eq!(s["workspaces"][0]["role"], "owner");
    // The creation also made a `general` channel the owner can post in.
    let g = me.conversation("general").await;
    me.post(&g.id, "hello from the first owner").await;
}

#[test]
fn admin_reset_deactivate_and_invites() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [
        ("PARLA_SERVER_DATA_DIR", data.to_str().unwrap()),
        ("PARLA_SERVER_PUBLIC_URL", "https://chat.example.org/parla"),
    ];
    let pw = d.path().join("pw");
    std::fs::write(&pw, "correct horse battery staple\n").unwrap();
    let p = pw.to_str().unwrap();
    let co = |h: &str| {
        run_env(
            d.path(),
            &[
                "admin",
                "create-owner",
                "--handle",
                h,
                "--email",
                &format!("{h}@example.org"),
                "--password-file",
                p,
            ],
            &env,
        )
    };
    assert_eq!(co("first").code, 0);
    assert_eq!(
        co("second").code,
        0,
        "a second owner joins the first workspace"
    );
    assert_eq!(co("second").code, 1, "handles are unique");
    let inv = run_env(
        d.path(),
        &["admin", "create-invite", "--email", "new@example.org"],
        &env,
    );
    assert_eq!(inv.code, 0, "{}", inv.err);
    assert!(
        inv.out
            .trim()
            .starts_with("https://chat.example.org/parla/invite/"),
        "{}",
        inv.out
    );
    let r = run_env(
        d.path(),
        &["admin", "reset-password", "first", "--password-file", p],
        &env,
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        run_env(d.path(), &["admin", "deactivate", "second"], &env).code,
        0
    );
    assert!(
        run_env(d.path(), &["admin", "list-users"], &env)
            .out
            .contains("second\towner\tdeactivated")
    );
    assert_eq!(
        run_env(d.path(), &["admin", "deactivate", "second", "--undo"], &env).code,
        0
    );
    assert_eq!(
        run_env(d.path(), &["admin", "deactivate", "nobody"], &env).code,
        1
    );
}

// ---------------------------------------------------------------- backup and restore

fn dir_of(base: &Path, name: &str) -> PathBuf {
    base.join(name)
}

#[tokio::test(flavor = "multi_thread")]
async fn backup_while_serving_then_restore_keeps_messages_and_files() {
    let d = tempfile::tempdir().unwrap();
    let mut srv = Server::start(d.path(), DEV);
    let a = Client::new(&srv.base, "tok-alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "remember this message").await;
    let body = b"file bytes that must survive".to_vec();
    let t: protocol::UploadTicket = a
        .create_file_resp("keep.txt", "text/plain", body.len(), None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, body.clone()).await.expect(204);
    a.complete_resp(&t.file.id).await.expect(200);
    a.post_with_files(&g.id, "with a file", &[&t.file.id])
        .await
        .expect(201);
    // The backup runs against the live server.
    let backup = dir_of(d.path(), "backup");
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    let r = run_env(d.path(), &["backup", backup.to_str().unwrap()], &env);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(backup.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["blobs"], "copy");
    assert_eq!(manifest["databases"][0]["file"], "org.db");
    assert!(manifest["databases"][0]["sha256"].as_str().unwrap().len() == 64);
    assert!(backup.join("files").is_dir());
    // It will not write over a non-empty directory.
    assert_eq!(
        run_env(d.path(), &["backup", backup.to_str().unwrap()], &env).code,
        1
    );
    // A draining stop with SIGTERM is a clean exit.
    assert_eq!(srv.terminate(), 0);
    // Restore refuses a non-empty directory without --force, then replaces it.
    let again = run_env(d.path(), &["restore", backup.to_str().unwrap()], &env);
    assert_eq!(again.code, 1);
    assert!(again.err.contains("--force"));
    // Restore into a fresh directory.
    let d2 = tempfile::tempdir().unwrap();
    let data2 = d2.path().join("data");
    let env2 = [("PARLA_SERVER_DATA_DIR", data2.to_str().unwrap())];
    let r = run_env(d2.path(), &["restore", backup.to_str().unwrap()], &env2);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(mode(&data2), 0o700);
    let srv2 = Server::start(d2.path(), DEV);
    let a2 = Client::new(&srv2.base, "tok-alice").await;
    let g2 = a2.conversation("general").await;
    let h = a2.history(&g2.id, "").await;
    let texts: Vec<String> = h.messages.iter().map(|m| m.text.clone()).collect();
    assert!(
        texts.iter().any(|t| t == "remember this message"),
        "{texts:?}"
    );
    assert!(
        h.messages
            .iter()
            .any(|m| m.ts == m.ts && !m.files.is_empty())
    );
    let _ = m;
    let fid = h
        .messages
        .iter()
        .find_map(|m| m.files.first().map(|f| f.id.clone()))
        .expect("file message");
    let got = a2.content_resp(&fid, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body, body);
    drop(srv2);
    // `--force` replaces whatever is there (here: the restored directory itself).
    let r = run_env(
        d2.path(),
        &["restore", backup.to_str().unwrap(), "--force"],
        &env2,
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
}

#[test]
fn restore_rejects_a_damaged_backup() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let env = [("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())];
    assert_eq!(run_env(d.path(), &["migrate"], &env).code, 0);
    let backup = d.path().join("b");
    assert_eq!(
        run_env(
            d.path(),
            &["backup", backup.to_str().unwrap(), "--blobs", "list"],
            &env
        )
        .code,
        0
    );
    assert!(backup.join("blobs.list").exists());
    let db = backup.join("org.db");
    let mut bytes = std::fs::read(&db).unwrap();
    let n = bytes.len() - 1;
    bytes[n] ^= 0xff;
    std::fs::write(&db, bytes).unwrap();
    let d2 = tempfile::tempdir().unwrap();
    let env2 = [(
        "PARLA_SERVER_DATA_DIR",
        d2.path().join("data").to_str().unwrap().to_owned(),
    )];
    let r = run_env(
        d2.path(),
        &["restore", backup.to_str().unwrap()],
        &[("PARLA_SERVER_DATA_DIR", env2[0].1.as_str())],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("manifest"), "{}", r.err);
}

// ---------------------------------------------------------------- serving

#[tokio::test(flavor = "multi_thread")]
async fn serve_logs_json_and_stops_cleanly_on_sigterm() {
    let d = tempfile::tempdir().unwrap();
    let mut srv = Server::start(d.path(), &[DEV[0], ("PARLA_SERVER_LOG_FORMAT", "json")]);
    let r = reqwest::get(format!("{}/readyz", srv.base)).await.unwrap();
    assert_eq!(r.status(), 200);
    let c = Client::new(&srv.base, "tok-alice").await;
    c.get("/v1/session").await.expect(200);
    assert_eq!(srv.terminate(), 0);
    let logs = srv.logs.lock().unwrap().clone();
    assert!(
        logs.iter().any(|l| l.contains("\"msg\":\"listening\"")),
        "{logs:?}"
    );
    assert!(
        logs.iter().any(|l| l.contains("\"msg\":\"stopped\"")),
        "{logs:?}"
    );
    let _ = json!(null);
}

// ---------------------------------------------------------------- admin recovery

use parla_server::store::{NewUser, OpenOptions, SqliteStorage, Storage, sql};

/// A data directory made through the store: `boss` is the primary owner of
/// the workspace but not an organisation owner, `tina` is a workspace owner
/// and an organisation owner, `ursula` is an organisation owner in no
/// workspace. Each of boss and tina has a browser session and a token.
struct Seeded {
    dir: tempfile::TempDir,
    ids: std::collections::HashMap<&'static str, String>,
}

fn seeded() -> Seeded {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    let st = SqliteStorage::open(data.join("org.db"), OpenOptions::default()).unwrap();
    st.create_org("Main").unwrap();
    let mk = |h: &str, role: &str| NewUser {
        handle: h.into(),
        email: Some(format!("{h}@example.org")),
        display_name: h.into(),
        org_role: role.into(),
        ..Default::default()
    };
    let (boss, ws) = st
        .setup_owner("Main", mk("boss", "member"), "x", None)
        .unwrap()
        .value;
    let tina = st.create_user(mk("tina", "owner")).unwrap().id;
    st.add_workspace_member(&ws, &tina, "owner").unwrap();
    let ursula = st.create_user(mk("ursula", "owner")).unwrap().id;
    let mut ids = std::collections::HashMap::new();
    for (name, id) in [("boss", &boss.id), ("tina", &tina), ("ursula", &ursula)] {
        ids.insert(name, id.clone());
    }
    for (n, who) in [("b", &boss.id), ("t", &tina)] {
        let tok = format!("tpat_{}", n.repeat(32));
        sql(&st)
            .create_pat(&parla_server::store::NewPat {
                user: who,
                name: "t",
                prefix: &tok[..14],
                hash: &parla_server::auth::tokens::sha256_hex(&tok),
                scopes: &test_support::sc::owned(&[test_support::sc::READS]),
                expires: None,
                source_ip: None,
            })
            .unwrap();
        let h = format!("{n}{}", "h".repeat(31));
        st.web_session_new(&h, "csrf", None, st.now_us() + 3_600_000_000, None)
            .unwrap();
        st.web_session_update(
            &h,
            Some(who),
            "full",
            None,
            None,
            st.now_us() + 3_600_000_000,
        )
        .unwrap();
    }
    Seeded { dir, ids }
}

impl Seeded {
    fn admin(&self, args: &[&str]) -> Run {
        let data = self.dir.path().join("data");
        let pw = self.dir.path().join("pw");
        std::fs::write(&pw, "correct horse battery staple\n").unwrap();
        let mut a = vec!["admin"];
        a.extend_from_slice(args);
        let pws = pw.to_str().unwrap().to_owned();
        if args[0] == "reset-password" {
            a.extend(["--password-file", &pws]);
        }
        run_env(
            self.dir.path(),
            &a,
            &[("PARLA_SERVER_DATA_DIR", data.to_str().unwrap())],
        )
    }

    fn store(&self) -> SqliteStorage {
        SqliteStorage::open(
            self.dir.path().join("data").join("org.db"),
            OpenOptions::default(),
        )
        .unwrap()
    }

    /// Whether the person still has a token or a browser session.
    fn has_access(&self, who: &str) -> bool {
        let st = self.store();
        let id = &self.ids[who];
        let sessions = st.web_session(&format!("{}{}", &who[..1], "h".repeat(31)), 0);
        !st.list_pats(id).unwrap().is_empty() || sessions.unwrap().is_some()
    }
}

#[test]
fn a_lost_second_factor_of_an_organisation_owner_is_reset_by_the_command_line() {
    let s = seeded();
    let st = s.store();
    st.set_credential(
        &s.ids["tina"],
        "totp",
        &json!({ "confirmed": true, "secret": "k".repeat(32) }).to_string(),
    )
    .unwrap();
    assert!(st.has_second_factor(&s.ids["tina"]).unwrap());
    assert!(s.has_access("tina"));
    drop(st);
    let r = s.admin(&["reset-second-factor", "tina"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!s.store().has_second_factor(&s.ids["tina"]).unwrap());
    assert!(!s.has_access("tina"), "tokens and sessions end with it");
    assert!(s.has_access("boss"), "nobody else is touched");
    assert_eq!(s.admin(&["reset-second-factor", "nobody"]).code, 1);
}

#[test]
fn the_command_line_deactivates_an_organisation_owner_and_a_primary_owner() {
    let s = seeded();
    // Tina is an organisation owner and the only other workspace owner is the
    // primary owner, who is not an organisation owner: nobody to borrow.
    let r = s.admin(&["deactivate", "tina"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(s.store().is_deactivated(&s.ids["tina"]).unwrap());
    assert!(!s.has_access("tina"), "access ends in the same write");
    // The last active organisation owner stays.
    let r = s.admin(&["deactivate", "ursula"]);
    assert_eq!(r.code, 1);
    assert!(r.err.contains("last organisation owner"), "{}", r.err);
    // The primary owner of the workspace can be deactivated here.
    let r = s.admin(&["deactivate", "boss"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(s.store().is_deactivated(&s.ids["boss"]).unwrap());
    assert!(!s.has_access("boss"));
    // And brought back.
    assert_eq!(s.admin(&["deactivate", "boss", "--undo"]).code, 0);
    assert!(!s.store().is_deactivated(&s.ids["boss"]).unwrap());
}

#[test]
fn reset_password_ends_sessions_tokens_and_devices() {
    let s = seeded();
    assert!(s.has_access("tina"));
    let r = s.admin(&["reset-password", "tina"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(!s.has_access("tina"), "web sessions and tokens end too");
    assert!(s.has_access("boss"));
}
