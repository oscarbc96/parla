//! Real mail delivery: the SMTP mailer, its templates, header safety, the
//! per-recipient limit per organisation, mail sealed in the jobs table,
//! retries through the scheduler, and the CLI.

use test_support as common;

use common::convs_people::{SEC, clock};
use common::db::sql_one;
use common::http::{Opts, TestServer};
use common::smtp::FakeSmtp;
use parla_server::auth::smtp::{MailConfig, MailEncryption, SmtpMailer};
use parla_server::auth::{Mail, Mailer, templates};
use parla_server::lang::Lang;
use parla_server::store::SystemClock;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn mail_cfg(port: u16) -> MailConfig {
    MailConfig {
        host: "127.0.0.1".into(),
        port,
        encryption: MailEncryption::None,
        username: None,
        password: None,
        from: "Parla <parla@example.org>".into(),
        reply_to: Some("help@example.org".into()),
        per_recipient_per_hour: 10,
        allow_plain_credentials: false,
    }
}

fn with_mail(cfg: MailConfig) -> Opts {
    Opts {
        tweak: Box::new(move |c| c.mail = Some(cfg)),
        ..Opts::default()
    }
}

async fn invite(srv: &TestServer, email: &str) -> common::http::Resp {
    let a = srv.client("alice").await;
    a.post_json(&a.wpath("/admin/invites"), &json!({ "email": email }))
        .await
}

#[tokio::test]
async fn an_invite_is_delivered_over_smtp_outside_the_request() {
    let smtp = FakeSmtp::start().await;
    let srv = TestServer::start_with(with_mail(mail_cfg(smtp.port))).await;
    srv.state.start_background();
    let r = invite(&srv, "guest@example.org").await.expect(201).json();
    assert_eq!(r["emailed"], true);
    let got = smtp.wait_for(1).await;
    assert_eq!(got.len(), 1, "one message");
    let m = &got[0];
    assert_eq!(m.from, "parla@example.org");
    assert_eq!(m.to, vec!["guest@example.org".to_owned()]);
    assert_eq!(
        m.header("subject").as_deref(),
        Some("You are invited to Parla")
    );
    assert!(m.header("from").unwrap().contains("parla@example.org"));
    assert_eq!(m.header("reply-to").as_deref(), Some("help@example.org"));
    assert!(m.header("date").is_some() && m.header("message-id").is_some());
    assert!(m.body.contains(r["url"].as_str().unwrap()), "{}", m.body);
    // The capability follows the mailer.
    let a = srv.client("alice").await;
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .contains(&"email_notifications".into())
    );
}

#[tokio::test]
async fn smtp_credentials_are_sent_and_wrong_ones_never_deliver() {
    let smtp = FakeSmtp::start_with(0, Some(("mailer", "s3cret"))).await;
    let mut cfg = mail_cfg(smtp.port);
    cfg.allow_plain_credentials = true;
    cfg.username = Some("mailer".into());
    cfg.password = Some("s3cret".into());
    let srv = TestServer::start_with(with_mail(cfg)).await;
    srv.state.start_background();
    invite(&srv, "one@example.org").await.expect(201);
    let got = smtp.wait_for(1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].auth, Some(("mailer".into(), "s3cret".into())));

    let bad = FakeSmtp::start_with(0, Some(("mailer", "other"))).await;
    let mut cfg = mail_cfg(bad.port);
    cfg.allow_plain_credentials = true;
    cfg.username = Some("mailer".into());
    cfg.password = Some("s3cret".into());
    let srv = TestServer::start_with(with_mail(cfg)).await;
    srv.state.start_background();
    invite(&srv, "two@example.org").await.expect(201);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(bad.messages().is_empty());
}

#[tokio::test]
async fn a_failed_send_is_retried_by_the_scheduler_with_backoff() {
    let smtp = FakeSmtp::start_with(2, None).await;
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_mail(mail_cfg(smtp.port))).await;
    srv.state.start_background();
    invite(&srv, "retry@example.org").await.expect(201);
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert!(smtp.messages().is_empty(), "first attempt refused");
    for _ in 0..4 {
        srv.advance(&clk, 120);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        if !smtp.messages().is_empty() {
            break;
        }
    }
    let got = smtp.messages();
    assert_eq!(got.len(), 1, "delivered once after retries");
    assert!(smtp.sessions() >= 3);
    // Nothing more arrives later.
    srv.advance(&clk, 3600);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(smtp.messages().len(), 1);
}

#[tokio::test]
async fn crlf_in_any_field_is_refused() {
    let mailer = SmtpMailer::new(mail_cfg(1), Arc::new(SystemClock));
    let ok = Mail {
        to: "a@example.org".into(),
        subject: "Hello".into(),
        body: "Body\r\nline two".into(),
    };
    assert!(mailer.check(&ok).is_ok());
    for (to, subject) in [
        ("a@example.org\r\nBcc: x@example.org", "Hello"),
        ("a@example.org", "Hello\r\nBcc: x@example.org"),
        ("a@example.org", "Hello\nX: y"),
        ("a@example.org>\r\n", "Hello"),
        ("a b@example.org", "Hello"),
        ("a@example.org, b@example.org", "Hello"),
        ("", "Hello"),
        ("not-an-address", "Hello"),
    ] {
        let m = Mail {
            to: to.into(),
            subject: subject.into(),
            body: "x".into(),
        };
        assert!(mailer.check(&m).is_err(), "{to:?} {subject:?}");
        assert!(mailer.send(m).is_err());
    }
    let mut bad = mail_cfg(1);
    bad.from = "x@example.org\r\nBcc: y@example.org".into();
    assert!(MailConfig::validate(&bad).is_err());
    let mut bad = mail_cfg(1);
    bad.reply_to = Some("nope".into());
    assert!(MailConfig::validate(&bad).is_err());
    assert!(MailConfig::validate(&mail_cfg(1)).is_ok());
}

#[tokio::test]
async fn a_recipient_gets_a_limited_number_of_messages_per_hour() {
    let smtp = FakeSmtp::start().await;
    let mut cfg = mail_cfg(smtp.port);
    cfg.per_recipient_per_hour = 2;
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_mail(cfg)).await;
    srv.state.start_background();
    let mailer = srv.state.auth.mailer();
    let mail = |to: &str| Mail {
        to: to.into(),
        subject: "Hi".into(),
        body: "x".into(),
    };
    assert!(mailer.send(mail("Spam@example.org")).is_ok());
    assert!(mailer.send(mail("spam@example.org")).is_ok());
    let e = mailer.send(mail("spam@example.org")).unwrap_err();
    assert!(e.contains("too many"), "{e}");
    assert!(
        mailer.send(mail("other@example.org")).is_ok(),
        "per recipient"
    );
    assert_eq!(smtp.wait_for(3).await.len(), 3);
    srv.advance(&clk, 3601);
    assert!(
        mailer.send(mail("spam@example.org")).is_ok(),
        "the window moved"
    );
    let _ = SEC;
}

#[test]
fn templates_are_plain_text_and_carry_no_header_breaks() {
    let t = templates::invite(Lang::En, "https://chat.example.org/invite/abc");
    assert!(t.body.contains("https://chat.example.org/invite/abc"));
    let t2 = templates::verification_code(Lang::En, "123456");
    assert!(t2.body.contains("123456") && t2.body.contains("15 minutes"));
    let t3 = templates::password_reset(Lang::En, "https://chat.example.org/reset/xyz");
    assert!(t3.body.contains("/reset/xyz"));
    let t4 = templates::export_ready(Lang::En, "https://chat.example.org/dl/q", 30);
    assert!(t4.body.contains("/dl/q") && t4.body.contains("30 minutes"));
    for t in [&t, &t2, &t3, &t4] {
        assert!(!t.subject.contains(['\r', '\n']) && !t.subject.is_empty());
        assert!(
            !t.body.contains('<') || !t.body.contains("</"),
            "plain text"
        );
    }
}

// ---- command line ----

fn run_env(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_parla-server"))
        .env_clear()
        .current_dir(dir)
        .args(args)
        .envs(env.iter().copied())
        .output()
        .expect("run parla-server");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[tokio::test]
async fn admin_test_mail_sends_one_message_and_reports_failure() {
    let smtp = FakeSmtp::start().await;
    let dir = tempfile::tempdir().unwrap();
    let port = smtp.port.to_string();
    let env = [
        (
            "PARLA_SERVER_DATA_DIR",
            dir.path().join("data").to_str().unwrap().to_owned(),
        ),
        ("PARLA_SERVER_MAIL_HOST", "127.0.0.1".to_owned()),
        ("PARLA_SERVER_MAIL_PORT", port),
        ("PARLA_SERVER_MAIL_ENCRYPTION", "none".to_owned()),
        ("PARLA_SERVER_MAIL_FROM", "parla@example.org".to_owned()),
    ];
    let d = dir.path().to_owned();
    let e2 = env.clone();
    let (code, out, err) = tokio::task::spawn_blocking(move || {
        let e: Vec<(&str, &str)> = e2.iter().map(|(k, v)| (*k, v.as_str())).collect();
        run_env(&d, &["admin", "test-mail", "me@example.org"], &e)
    })
    .await
    .unwrap();
    assert_eq!(code, 0, "{out}{err}");
    let got = smtp.wait_for(1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].to, vec!["me@example.org".to_owned()]);
    // Doctor checks the shape only: it never connects.
    let before = smtp.sessions();
    let d = dir.path().to_owned();
    let e3 = env.clone();
    let (code, out, _) = tokio::task::spawn_blocking(move || {
        let e: Vec<(&str, &str)> = e3.iter().map(|(k, v)| (*k, v.as_str())).collect();
        run_env(&d, &["doctor"], &e)
    })
    .await
    .unwrap();
    assert!(out.contains("mail"), "{out}");
    assert_eq!(smtp.sessions(), before, "doctor does not connect");
    let _ = code;
    // No server behind the port: a clear error and a non-zero exit.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port().to_string()
    };
    let d = dir.path().to_owned();
    let (code, _, err) = tokio::task::spawn_blocking(move || {
        run_env(
            &d,
            &["admin", "test-mail", "me@example.org"],
            &[
                ("PARLA_SERVER_DATA_DIR", "data"),
                ("PARLA_SERVER_MAIL_HOST", "127.0.0.1"),
                ("PARLA_SERVER_MAIL_PORT", &dead),
                ("PARLA_SERVER_MAIL_ENCRYPTION", "none"),
                ("PARLA_SERVER_MAIL_FROM", "parla@example.org"),
            ],
        )
    })
    .await
    .unwrap();
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("mail"), "{err}");
}

#[tokio::test]
async fn mail_settings_are_validated_and_doctor_fails_on_a_bad_shape() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_owned();
    let base = [("PARLA_SERVER_DATA_DIR", "data")];
    let (code, _, err) = tokio::task::spawn_blocking(move || {
        let mut e = base.to_vec();
        e.push(("PARLA_SERVER_MAIL_HOST", "smtp.example.org"));
        e.push(("PARLA_SERVER_MAIL_ENCRYPTION", "bogus"));
        run_env(&d, &["doctor"], &e)
    })
    .await
    .unwrap();
    assert_ne!(code, 0);
    assert!(err.contains("mail.encryption"), "{err}");
    let d = dir.path().to_owned();
    let (code, out, err) = tokio::task::spawn_blocking(move || {
        run_env(
            &d,
            &["doctor"],
            &[
                ("PARLA_SERVER_DATA_DIR", "data"),
                ("PARLA_SERVER_MAIL_HOST", "smtp.example.org"),
            ],
        )
    })
    .await
    .unwrap();
    // A host without a sender address is a failed check.
    assert_ne!(code, 0, "{out}{err}");
    assert!(format!("{out}{err}").contains("mail.from"), "{out}{err}");
}

#[test]
fn smtp_credentials_are_refused_without_tls() {
    use parla_server::auth::smtp::{MailConfig, MailEncryption};
    let mut cfg = MailConfig {
        host: "mail.example.org".into(),
        port: 25,
        encryption: MailEncryption::None,
        username: Some("mailer".into()),
        password: Some("pw".repeat(4)),
        from: "Parla <parla@example.org>".into(),
        reply_to: None,
        per_recipient_per_hour: 10,
        allow_plain_credentials: false,
    };
    assert!(cfg.validate().is_err(), "credentials over plain text");
    // Even a loopback host needs the explicit test flag.
    cfg.host = "127.0.0.1".into();
    assert!(cfg.validate().is_err());
    cfg.allow_plain_credentials = true;
    assert!(cfg.validate().is_ok(), "the test flag allows it");
    cfg.allow_plain_credentials = false;
    for enc in [MailEncryption::StartTls, MailEncryption::Tls] {
        cfg.encryption = enc;
        assert!(cfg.validate().is_ok(), "{enc:?}");
    }
    // No credentials, no TLS: a trusted relay is fine.
    cfg.encryption = MailEncryption::None;
    cfg.username = None;
    cfg.password = None;
    assert!(cfg.validate().is_ok());
}

#[tokio::test]
async fn queued_mail_is_sealed_at_rest_and_the_job_row_goes_when_it_is_delivered() {
    if common::pg::sqlite_only("it reads the SQLite file or its key table") {
        return;
    }
    use common::smtp::FakeSmtp;
    use parla_server::auth::smtp::{MailConfig, MailEncryption};
    let cfg = |port: u16| MailConfig {
        host: "127.0.0.1".into(),
        port,
        encryption: MailEncryption::None,
        username: None,
        password: None,
        from: "Parla <parla@example.org>".into(),
        reply_to: None,
        per_recipient_per_hour: 10,
        allow_plain_credentials: false,
    };
    let key = parla_server::crypt::SecretKey::generate();
    let start = |smtp_port: u16, key: String| {
        TestServer::start_with(common::http::Opts {
            tweak: Box::new(move |c| {
                c.mail = Some(cfg(smtp_port));
                c.encryption.master_key =
                    Some(parla_server::crypt::SecretKey::parse(&key).unwrap());
            }),
            ..Default::default()
        })
    };
    // A relay that refuses: the mail waits in the queue, sealed.
    let down = FakeSmtp::start_with(1000, None).await;
    let srv = start(down.port, key.clone()).await;
    srv.state.start_background();
    let a = srv.client("alice").await;
    a.post_json(
        &a.wpath("/admin/invites"),
        &json!({ "email": "queued.person@example.org" }),
    )
    .await
    .expect(201);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let queued = sql_one(
        &srv,
        "SELECT group_concat(payload_json, ' ') FROM jobs WHERE kind = 'mail_send'",
    );
    assert!(
        queued.len() > 4 && queued != "NULL",
        "the mail is queued: {queued}"
    );
    assert!(
        !queued.contains("queued.person"),
        "the queued mail is readable in the jobs table: {queued}"
    );
    // A relay that accepts: delivered, and the row is gone at once.
    let up = FakeSmtp::start().await;
    let srv2 = start(up.port, key).await;
    srv2.state.start_background();
    let a2 = srv2.client("alice").await;
    a2.post_json(
        &a2.wpath("/admin/invites"),
        &json!({ "email": "delivered.person@example.org" }),
    )
    .await
    .expect(201);
    let got = up.wait_for(1).await;
    assert_eq!(
        got[0].header("To").as_deref(),
        Some("delivered.person@example.org")
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        sql_one(&srv2, "SELECT count(*) FROM jobs WHERE kind = 'mail_send'"),
        "0"
    );
}

fn mail_cfg_without_reply_to(port: u16) -> MailConfig {
    MailConfig {
        host: "127.0.0.1".into(),
        port,
        encryption: MailEncryption::None,
        username: None,
        password: None,
        from: "Parla <parla@example.org>".into(),
        reply_to: None,
        per_recipient_per_hour: 50,
        allow_plain_credentials: false,
    }
}

fn mailer(per_recipient: u32) -> parla_server::auth::smtp::SmtpMailer {
    let mut cfg = mail_cfg_without_reply_to(25);
    cfg.per_recipient_per_hour = per_recipient;
    parla_server::auth::smtp::SmtpMailer::new(
        cfg,
        std::sync::Arc::new(parla_server::store::SystemClock),
    )
}

#[test]
fn the_recipient_table_is_per_organisation() {
    let m = mailer(50);
    m.set_limiter_sizes(3, 8);
    for i in 0..3 {
        m.count_message(Some("o_a"), &format!("u{i}@example.com"))
            .unwrap();
    }
    // A is full for new recipients; B is not touched by it.
    assert!(m.count_message(Some("o_a"), "u9@example.com").is_err());
    m.count_message(Some("o_b"), "u9@example.com").unwrap();
    // Known recipients of A still count normally.
    m.count_message(Some("o_a"), "u0@example.com").unwrap();
}

#[test]
fn organisations_tracked_are_bounded_least_recently_used_first() {
    let m = mailer(1);
    m.set_limiter_sizes(10, 2);
    m.count_message(Some("o_a"), "x@example.com").unwrap();
    assert!(m.count_message(Some("o_a"), "x@example.com").is_err());
    m.count_message(Some("o_b"), "x@example.com").unwrap();
    // C pushes out A (the least recently used): A's counters start again.
    m.count_message(Some("o_c"), "x@example.com").unwrap();
    m.count_message(Some("o_a"), "x@example.com").unwrap();
    // C was used after B, so B went when A came back.
    assert!(m.count_message(Some("o_c"), "x@example.com").is_err());
}
