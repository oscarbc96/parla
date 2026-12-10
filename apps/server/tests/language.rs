//! The language of the server's pages and mail (protocol 6.4a):
//! `Accept-Language`, the owner's default, a member's own language, and the
//! catalog and templates in every language.

use test_support as common;

use common::auth::*;
use parla_server::lang::{self, Lang, text};
use serde_json::json;

struct Got {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: String,
}

impl Got {
    fn header(&self, n: &str) -> String {
        self.headers
            .get(n)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }
    fn cookie(&self) -> String {
        self.headers
            .get_all("set-cookie")
            .iter()
            .find_map(|v| {
                v.to_str()
                    .unwrap()
                    .strip_prefix("parla_sid=")
                    .map(|r| r.split(';').next().unwrap().to_owned())
            })
            .unwrap_or_default()
    }
    fn csrf(&self) -> String {
        let key = "name=\"csrf\" value=\"";
        let i = self.body.find(key).expect("csrf") + key.len();
        self.body[i..i + self.body[i..].find('"').unwrap()].to_owned()
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
}

async fn fetch(r: reqwest::RequestBuilder) -> Got {
    let r = r.send().await.expect("request");
    Got {
        status: r.status().as_u16(),
        headers: r.headers().clone(),
        body: r.text().await.unwrap_or_default(),
    }
}

async fn get(srv: &common::http::TestServer, path: &str, al: Option<&str>) -> Got {
    let mut r = client().get(format!("{}{path}", srv.base));
    if let Some(al) = al {
        r = r.header("accept-language", al);
    }
    fetch(r).await
}

async fn post(
    srv: &common::http::TestServer,
    path: &str,
    cookie: &str,
    al: Option<&str>,
    fields: &[(&str, &str)],
) -> Got {
    let mut r = client()
        .post(format!("{}{path}", srv.base))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("cookie", format!("parla_sid={cookie}"))
        .body(serde_urlencoded::to_string(fields).unwrap());
    if let Some(al) = al {
        r = r.header("accept-language", al);
    }
    fetch(r).await
}

fn lang_of(g: &Got) -> String {
    let key = "<html lang=\"";
    let i = g.body.find(key).expect("lang attribute") + key.len();
    g.body[i..i + g.body[i..].find('"').unwrap()].to_owned()
}

#[tokio::test]
async fn accept_language_chooses_the_page_language() {
    let srv = start().await;
    let path = authorize_path(&auth_req());
    let en = get(&srv, &path, None).await;
    assert_eq!(en.status, 200);
    assert_eq!(lang_of(&en), "en");
    assert_eq!(en.header("content-language"), "en");
    assert!(en.body.contains("Sign in"), "{}", en.body);
    let es = get(&srv, &path, Some("es-ES,es;q=0.9,en;q=0.5")).await;
    assert_eq!(lang_of(&es), "es");
    assert_eq!(es.header("content-language"), "es");
    assert!(es.body.contains("Iniciar sesión"), "{}", es.body);
    assert!(!es.body.contains("Sign in"), "{}", es.body);
    let ca = get(&srv, &path, Some("ca")).await;
    assert_eq!(lang_of(&ca), "ca");
    assert_eq!(ca.header("content-language"), "ca");
    assert!(ca.body.contains("Inicia la sessió"), "{}", ca.body);
}

#[tokio::test]
async fn q_values_wildcards_and_junk_are_handled() {
    let srv = start().await;
    let path = authorize_path(&auth_req());
    for (al, want) in [
        ("fr;q=0.9, ca;q=0.8, es;q=0.1", "ca"),
        ("es;q=0.2, ca;q=0.7", "ca"),
        ("es;q=0, en", "en"),
        ("de, es;q=0.4", "es"),
        ("de-DE, fr", "en"),
        ("*", "en"),
        ("ES-mx", "es"),
        ("ca_ES", "ca"),
        ("", "en"),
        (";;;,,,;q=", "en"),
        ("es;q=abc", "es"),
        ("es;q=5, ca;q=0.9", "es"),
    ] {
        let g = get(&srv, &path, Some(al)).await;
        assert_eq!(g.status, 200, "{al}");
        assert_eq!(lang_of(&g), want, "Accept-Language: {al:?}");
        assert_eq!(g.header("content-language"), want, "{al:?}");
    }
    // A long header of many tags is read up to a bound and never fails.
    let many = format!("{}ca", "xx;q=0.5, ".repeat(400));
    let g = get(&srv, &path, Some(&many)).await;
    assert_eq!(g.status, 200);
    let tag = "a".repeat(3000);
    let g = get(&srv, &path, Some(&format!("{tag}, es"))).await;
    assert_eq!(g.status, 200);
    assert!(["en", "es"].contains(&lang_of(&g).as_str()));
}

#[tokio::test]
async fn every_page_and_its_errors_follow_the_language() {
    let srv = start_empty(|c| c.public_url = "http://127.0.0.1:1".into()).await;
    // Setup, invite, reset and sign-up pages, each with a lang attribute and
    // header, and different words per language.
    for path in ["/setup", "/reset", "/invite/nope", "/signup", "/reset/nope"] {
        let en = get(&srv, path, None).await;
        let es = get(&srv, path, Some("es")).await;
        let ca = get(&srv, path, Some("ca")).await;
        assert_eq!(lang_of(&en), "en", "{path}");
        assert_eq!(lang_of(&es), "es", "{path}");
        assert_eq!(lang_of(&ca), "ca", "{path}");
        assert_eq!(es.header("content-language"), "es", "{path}");
        assert_eq!(en.status, es.status, "{path}");
        assert_eq!(en.status, ca.status, "{path}");
        assert_ne!(en.body, es.body, "{path}");
        assert_ne!(es.body, ca.body, "{path}");
    }
    // A form error follows the request's language, not the page's first one.
    let p = get(&srv, "/setup", Some("es")).await;
    let r = post(
        &srv,
        "/setup",
        &p.cookie(),
        Some("ca"),
        &[
            ("csrf", &p.csrf()),
            ("setup_token", "wrong-token-for-tests"),
            ("workspace", "W"),
            ("handle", "ann"),
            ("email", "ann@example.org"),
            ("password", "long enough password"),
        ],
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(lang_of(&r), "ca");
    assert!(r.body.contains("El token de configuració"), "{}", r.body);
}

#[tokio::test]
async fn a_bad_sign_in_reads_in_the_requested_language() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let p = get(&srv, &authorize_path(&auth_req()), Some("es")).await;
    let r = post(
        &srv,
        "/signin",
        &p.cookie(),
        Some("es"),
        &[
            ("csrf", &p.csrf()),
            ("identifier", "alice"),
            ("password", "not the password"),
        ],
    )
    .await;
    assert_eq!(r.status, 401);
    assert!(
        r.body
            .contains("El identificador, el correo o la contraseña no son correctos."),
        "{}",
        r.body
    );
    assert_eq!(r.header("content-language"), "es");
}

#[tokio::test]
async fn the_default_language_is_an_owner_setting() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let path = authorize_path(&auth_req());
    assert_eq!(lang_of(&get(&srv, &path, None).await), "en");
    b.patch_json("/v1/admin/org", &json!({"default_language": "es"}))
        .await
        .expect(403);
    for bad in [json!("xx"), json!("es-ES"), json!(5), json!("")] {
        a.patch_json("/v1/admin/org", &json!({"default_language": bad}))
            .await
            .expect(400);
    }
    let r = a
        .patch_json("/v1/admin/org", &json!({"default_language": "es"}))
        .await;
    r.expect(200);
    assert_eq!(r.json()["default_language"], "es");
    assert_eq!(
        a.get("/v1/admin/org").await.json()["default_language"],
        "es"
    );
    // No header: the default. A header the server has: the header. One it
    // has not: the default.
    let g = get(&srv, &path, None).await;
    assert_eq!(lang_of(&g), "es");
    assert_eq!(g.header("content-language"), "es");
    assert_eq!(lang_of(&get(&srv, &path, Some("ca")).await), "ca");
    assert_eq!(lang_of(&get(&srv, &path, Some("en")).await), "en");
    assert_eq!(lang_of(&get(&srv, &path, Some("fr")).await), "es");
    // null clears it.
    let r = a
        .patch_json("/v1/admin/org", &json!({"default_language": null}))
        .await;
    r.expect(200);
    assert!(r.json()["default_language"].is_null());
    assert_eq!(lang_of(&get(&srv, &path, None).await), "en");
}

#[tokio::test]
async fn a_member_sets_and_reads_their_language() {
    let srv = start().await;
    let b = srv.client("bob").await;
    let me = b.bootstrap().await.self_id;
    let p = |l: serde_json::Value| json!({ "language": l });
    for bad in [json!("xx"), json!("es-ES"), json!(3)] {
        b.patch_json("/v1/me/profile", &p(bad)).await.expect(400);
    }
    b.patch_json("/v1/me/profile", &p(json!("ca")))
        .await
        .expect(200);
    let r = b
        .get(&b.wpath(&format!("/members/{me}/profile")))
        .await
        .expect(200)
        .json();
    assert_eq!(r["language"], "ca");
    b.patch_json("/v1/me/profile", &p(json!(null)))
        .await
        .expect(200);
    let r = b
        .get(&b.wpath(&format!("/members/{me}/profile")))
        .await
        .expect(200)
        .json();
    assert!(r.get("language").is_none_or(|l| l.is_null()), "{r}");
    // Others do not see it.
    let a = srv.client("alice").await;
    b.patch_json("/v1/me/profile", &p(json!("es")))
        .await
        .expect(200);
    let seen = a
        .get(&a.wpath(&format!("/members/{me}/profile")))
        .await
        .expect(200)
        .json();
    assert!(seen.get("language").is_none_or(|l| l.is_null()), "{seen}");
}

#[tokio::test]
async fn mail_follows_the_recipient_then_the_default() {
    let srv = start().await;
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let reset = |email: &'static str, al: Option<&'static str>| {
        let srv = &srv;
        async move {
            let p = get(srv, "/reset", al).await;
            post(
                srv,
                "/reset",
                &p.cookie(),
                al,
                &[("csrf", &p.csrf()), ("email", email)],
            )
            .await;
        }
    };
    // Nothing known: English.
    reset("alice@example.org", None).await;
    let m = mailer.take();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].subject, "Reset your Parla password");
    // The default language applies to a recipient without a preference, even
    // when the request asked for another.
    a.patch_json("/v1/admin/org", &json!({"default_language": "es"}))
        .await
        .expect(200);
    reset("alice@example.org", Some("ca")).await;
    let m = mailer.take();
    assert_eq!(m[0].subject, "Restablece tu contraseña de Parla", "{m:?}");
    assert!(m[0].body.contains("/reset/"));
    // The recipient's own preference beats the default and the request.
    b.patch_json("/v1/me/profile", &json!({"language": "ca"}))
        .await
        .expect(200);
    reset("bob@example.org", Some("en")).await;
    let m = mailer.take();
    assert_eq!(m[0].subject, "Restableix la contrasenya de Parla", "{m:?}");
}

#[tokio::test]
async fn signing_in_stores_the_language_once() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let me = a.bootstrap().await.self_id;
    let profile = |c: common::http::Client, me: String| async move {
        c.get(&c.wpath(&format!("/members/{me}/profile")))
            .await
            .json()
    };
    assert!(
        profile(a.clone(), me.clone())
            .await
            .get("language")
            .is_none_or(|l| l.is_null())
    );
    let sign_in = |al: &'static str| {
        let srv = &srv;
        async move {
            let p = get(srv, &authorize_path(&auth_req()), Some(al)).await;
            let r = post(
                srv,
                "/signin",
                &p.cookie(),
                Some(al),
                &[
                    ("csrf", &p.csrf()),
                    ("identifier", "alice"),
                    ("password", GOOD_PASSWORD),
                ],
            )
            .await;
            assert_eq!(r.status, 303, "{}", r.body);
        }
    };
    sign_in("ca").await;
    assert_eq!(profile(a.clone(), me.clone()).await["language"], "ca");
    // A preference already there is not overwritten by a later header.
    sign_in("es").await;
    assert_eq!(profile(a.clone(), me.clone()).await["language"], "ca");
}

#[tokio::test]
async fn the_unsubscribe_page_follows_the_language() {
    let srv = start().await;
    let token = "a".repeat(32);
    let g = get(&srv, &format!("/v1/unsubscribe/{token}"), Some("es")).await;
    assert_eq!(g.status, 200);
    assert_eq!(lang_of(&g), "es");
    assert_eq!(g.header("content-language"), "es");
    assert!(!g.body.contains("Stop emails"), "{}", g.body);
}

#[test]
fn every_key_exists_in_every_language() {
    let keys: Vec<&str> = lang::keys().collect();
    assert!(keys.len() > 100, "{} keys", keys.len());
    for k in &keys {
        let cols = lang::row(k).unwrap();
        for (l, c) in Lang::ALL.iter().zip(cols) {
            assert!(!c.trim().is_empty(), "{k} has no {} text", l.code());
        }
        for c in &cols[1..] {
            assert_eq!(lang::placeholders(c), lang::placeholders(cols[0]), "{k}");
        }
    }
    // The three languages really differ (a copied English text is a gap).
    let same: Vec<&&str> = keys
        .iter()
        .filter(|k| {
            let c = lang::row(k).unwrap();
            c[0] == c[1] && c[0].split_whitespace().count() > 2
        })
        .collect();
    assert!(same.is_empty(), "untranslated Spanish: {same:?}");
    let same: Vec<&&str> = keys
        .iter()
        .filter(|k| {
            let c = lang::row(k).unwrap();
            c[0] == c[2] && c[0].split_whitespace().count() > 2
        })
        .collect();
    assert!(same.is_empty(), "untranslated Catalan: {same:?}");
}

#[test]
fn every_mail_reads_in_every_language() {
    use parla_server::auth::templates as t;
    let digest = parla_server::store::Digest {
        to: Some("x@example.org".into()),
        token: Some("tok".into()),
        lines: vec![parla_server::store::DigestLine {
            name: "general".into(),
            mentions: 2,
            directs: 1,
            list_items: 3,
            texts: vec![],
        }],
    };
    let mut subjects = std::collections::HashSet::new();
    for l in Lang::ALL {
        let all = [
            t::invite(l, "https://h/invite/x"),
            t::verification_code(l, "123456"),
            t::signin_code(l, "123456"),
            t::email_change_code(l, "123456"),
            t::email_change_notice(l),
            t::second_factor_reset_notice(l),
            t::password_reset(l, "https://h/reset/x"),
            t::passkey_added(l, "Laptop"),
            t::digest(l, &digest, "https://h"),
            t::export_ready(l, "https://h/dl", 30),
            t::test_message(l),
        ];
        for m in &all {
            assert!(!m.subject.is_empty() && !m.body.is_empty());
            assert!(!m.subject.contains(['\r', '\n', '{', '}']), "{}", m.subject);
            assert!(
                !m.body.contains(['{', '}']),
                "unfilled placeholder: {}",
                m.body
            );
            subjects.insert((l, m.subject.clone()));
        }
    }
    assert_eq!(subjects.len(), 33, "subjects differ by language");
    let es = t::digest(Lang::Es, &digest, "https://h").body;
    assert!(
        es.contains("2 menciones")
            && es.contains("1 mensaje directo")
            && es.contains("3 elementos de lista"),
        "{es}"
    );
}

/// The text between tags of a Rust string literal of a page template.
fn sentences_outside_markup(src: &str) -> Vec<String> {
    let mut found = vec![];
    for (n, line) in src.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with("//") || t.starts_with("const CSS") {
            continue;
        }
        let mut rest = line;
        while let Some(i) = rest.find('"') {
            let after = &rest[i + 1..];
            let mut end = None;
            let b = after.as_bytes();
            let mut k = 0;
            while k < b.len() {
                if b[k] == b'\\' {
                    k += 2;
                    continue;
                }
                if b[k] == b'"' {
                    end = Some(k);
                    break;
                }
                k += 1;
            }
            let Some(e) = end else { break };
            let lit = &after[..e];
            rest = &after[e + 1..];
            if !lit.contains('<') && lit.contains('=') {
                continue; // an attribute list
            }
            // Drop tags and attributes, entities and escapes, then look for
            // two words in a row: a sentence.
            let mut text = String::new();
            let mut in_tag = false;
            for c in lit.chars() {
                match c {
                    '<' => in_tag = true,
                    '>' => {
                        in_tag = false;
                        text.push('|');
                    }
                    _ if !in_tag => text.push(c),
                    _ => {}
                }
            }
            let words: Vec<&str> = text
                .split(|c: char| !c.is_alphabetic())
                .filter(|w| w.len() >= 3)
                .collect();
            let has_pair = text.split('|').any(|seg| {
                seg.split_whitespace()
                    .filter(|w| w.chars().all(char::is_alphabetic) && w.len() >= 2)
                    .count()
                    >= 2
            });
            if has_pair && words.len() >= 2 {
                found.push(format!("line {}: {lit}", n + 1));
            }
        }
    }
    found
}

#[test]
fn templates_hold_no_hard_coded_sentence() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/server/http/src");
    for f in ["http/pages_ui.rs", "http/share.rs", "auth/templates.rs"] {
        let src = std::fs::read_to_string(root.join(f)).unwrap();
        // Tests of the module itself are not templates.
        let src = src.split("#[cfg(test)]").next().unwrap();
        let found = sentences_outside_markup(src);
        assert!(found.is_empty(), "{f} holds sentences: {found:#?}");
    }
    // The checker itself sees a sentence.
    assert!(!sentences_outside_markup("let a = \"<p>Sign in now</p>\";").is_empty());
    assert!(sentences_outside_markup("let a = \"<p class=\\\"hint\\\"></p>\";").is_empty());
}

#[test]
fn an_unknown_catalog_key_returns_the_key() {
    assert_eq!(text(Lang::En, "no.such.key"), "no.such.key");
    assert_ne!(text(Lang::En, "p.allow"), "p.allow");
}
