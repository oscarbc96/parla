//! The command-line and settings tests split from `mail` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::smtp::FakeSmtp;
use std::path::Path;
use test_support as common;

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
