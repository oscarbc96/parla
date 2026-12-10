//! Passwordless sign-in with an emailed code (protocol 5.8).

use test_support as common;

use common::auth::*;
use common::http::Client;
use serde_json::json;

fn code_of(body: &str) -> String {
    body.split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn off_by_default_then_offered_and_signs_in_with_a_single_use_code() {
    let srv = start().await;
    let mailer = srv.mailer();
    let a = Client::new(&srv.base, "tok-alice").await;
    // Mail is configured but the workspace has not enabled it.
    let d: serde_json::Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!d["auth"]["methods"].to_string().contains("email_code"));
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert!(!p.body.contains("Email me a code"));
    assert_eq!(
        b.post(
            "/signin/email",
            &[("csrf", &p.csrf()), ("email", "alice@example.org")]
        )
        .await
        .status,
        403
    );
    a.patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
        .await
        .expect(200);
    let d: serde_json::Value = reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(d["auth"]["methods"].to_string().contains("email_code"));
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert!(p.body.contains("Email me a code"));
    let csrf = p.csrf();
    let asked = b
        .post(
            "/signin/email",
            &[("csrf", &csrf), ("email", "alice@example.org")],
        )
        .await;
    assert_eq!(asked.status, 200, "{}", asked.body);
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "alice@example.org");
    let code = code_of(&sent[0].body);
    // A wrong code does not sign in; the right one does, once.
    let bad = b
        .post(
            "/signin/email",
            &[
                ("csrf", &csrf),
                ("email", "alice@example.org"),
                ("code", "000000"),
            ],
        )
        .await;
    assert_eq!(bad.status, 401);
    let ok = b
        .post(
            "/signin/email",
            &[
                ("csrf", &csrf),
                ("email", "alice@example.org"),
                ("code", &code),
            ],
        )
        .await;
    assert_eq!(ok.status, 303, "{}", ok.body);
    assert!(ok.location().ends_with("/oauth/continue"));
    let mut b2 = Browser::new(&srv);
    let csrf2 = b2.get(&authorize_path(&auth_req())).await.csrf();
    let again = b2
        .post(
            "/signin/email",
            &[
                ("csrf", &csrf2),
                ("email", "alice@example.org"),
                ("code", &code),
            ],
        )
        .await;
    assert_eq!(again.status, 401, "single use");
}

#[tokio::test]
async fn an_unknown_address_gets_the_same_answer_and_no_mail_and_guesses_burn_the_code() {
    let srv = start().await;
    let mailer = srv.mailer();
    let a = Client::new(&srv.base, "tok-alice").await;
    a.patch_json("/v1/admin/org", &json!({"email_code_sign_in": true}))
        .await
        .expect(200);
    let mut b = Browser::new(&srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let known = b
        .post(
            "/signin/email",
            &[("csrf", &csrf), ("email", "alice@example.org")],
        )
        .await;
    let code = code_of(&mailer.take()[0].body);
    let unknown = b
        .post(
            "/signin/email",
            &[("csrf", &csrf), ("email", "nobody@example.org")],
        )
        .await;
    assert_eq!(known.status, unknown.status);
    assert_eq!(
        known.normalised().replace("alice@", "x@"),
        unknown.normalised().replace("nobody@", "x@")
    );
    assert!(mailer.take().is_empty(), "no mail for an unknown address");
    for n in 0..5 {
        let g = format!("11111{n}");
        let r = b
            .post(
                "/signin/email",
                &[
                    ("csrf", &csrf),
                    ("email", "alice@example.org"),
                    ("code", &g),
                ],
            )
            .await;
        assert!(r.status == 401 || r.status == 429, "{}", r.status);
    }
    let r = b
        .post(
            "/signin/email",
            &[
                ("csrf", &csrf),
                ("email", "alice@example.org"),
                ("code", &code),
            ],
        )
        .await;
    assert_ne!(r.status, 303, "the code was burnt by the guesses");
}
