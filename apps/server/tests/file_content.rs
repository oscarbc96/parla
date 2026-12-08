//! Search inside files and previews for files the server cannot render
//! (protocol 9.2.2 and 9.3.2): text extraction in a heavy job, visibility of
//! content hits, the workspace switch and the client-supplied preview image;
//! file titles and upload idempotency keys.

use crate::common;

use common::DAY;
use common::auth::*;
use common::convs_people::{T0, clock, events_of, has, quiet, retry_unavailable};
use common::files_search::{jpeg_with_orientation, png};
use common::http::{Client, Opts, TestServer};
use common::waits::{until_holds, until_holds_within_a_minute};
use parla_protocol::{ErrorCode, File, Message, UploadTicket};
use parla_server::extract::job::{TestHook, set_test_hook};
use parla_server::extract::{Limits, Skip, extract, extract_with, precheck_pdf};
use parla_server::store::sql;
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

// ------------------------------------------------------------------ helpers

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in entries {
        w.start_file(*name, o).unwrap();
        w.write_all(body).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn docx(text: &str) -> Vec<u8> {
    let doc = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    );
    zip_of(&[
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        ),
        ("word/document.xml", doc.as_bytes()),
    ])
}

fn xlsx(cell: &str) -> Vec<u8> {
    let shared = format!(
        "<?xml version=\"1.0\"?><sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><si><t>{cell}</t></si></sst>"
    );
    zip_of(&[
        ("[Content_Types].xml", b"<Types/>"),
        ("xl/workbook.xml", b"<workbook/>"),
        ("xl/sharedStrings.xml", shared.as_bytes()),
    ])
}

fn pptx(text: &str) -> Vec<u8> {
    let slide = format!(
        "<?xml version=\"1.0\"?><p:sld xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"
    );
    zip_of(&[
        ("[Content_Types].xml", b"<Types/>"),
        ("ppt/presentation.xml", b"<p/>"),
        ("ppt/slides/slide1.xml", slide.as_bytes()),
    ])
}

fn pdf(pages: &[&str]) -> Vec<u8> {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
    );
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids: Vec<Object> = vec![];
    for t in pages {
        let content = format!("BT /F1 12 Tf 72 700 Td ({t}) Tj ET");
        let c = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let p = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => c, "Resources" => res,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(p.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => pages.len() as i64,
        }),
    );
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    let mut out = vec![];
    doc.save_to(&mut out).unwrap();
    out
}

fn utf16(text: &str, le: bool) -> Vec<u8> {
    let mut out = if le {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for u in text.encode_utf16() {
        out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
    }
    out
}

struct Env {
    srv: TestServer,
    a: Client,
    b: Client,
    general: String,
}

async fn env() -> Env {
    let srv = TestServer::start().await;
    env_of(srv).await
}

async fn env_of(srv: TestServer) -> Env {
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let general = a.conversation("general").await.id;
    Env { srv, a, b, general }
}

/// Uploads `bytes` and shares them in `conv`.
async fn share(c: &Client, conv: &str, name: &str, mime: &str, bytes: Vec<u8>) -> File {
    let f = c.upload(name, mime, bytes).await;
    c.post_with_files(conv, "", &[&f.id]).await.expect(201);
    f
}

/// Waits until no extraction job is queued or running.
async fn idle(srv: &TestServer) {
    for _ in 0..600 {
        if sql(&*srv.storage()).jobs_of_kind("file_text").unwrap() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("extraction jobs did not finish");
}

async fn hits(c: &Client, q: &str) -> Vec<Value> {
    c.search_resp("files", &format!("q={q}"))
        .await
        .expect(200)
        .json()["items"]
        .as_array()
        .unwrap()
        .clone()
}

/// Waits for the extraction queue, then returns the hits of `q`.
async fn hits_after_idle(e: &Env, q: &str) -> Vec<Value> {
    idle(&e.srv).await;
    hits(&e.a, q).await
}

async fn file_json(c: &Client, id: &str) -> Value {
    c.file_meta(id).await.expect(200).json()
}

// -------------------------------------------------------------- 1. content

#[tokio::test]
async fn text_content_is_searchable_with_a_snippet() {
    let e = env().await;
    let f = share(
        &e.a,
        &e.general,
        "notes.txt",
        "text/plain",
        b"Field notes\nThe quokka habitat survey found three burrows.\n".to_vec(),
    )
    .await;
    let h = hits_after_idle(&e, "quokka").await;
    assert_eq!(h.len(), 1, "content is searched");
    assert_eq!(h[0]["file"]["id"], f.id);
    let snippet = h[0]["snippet"].as_str().expect("a snippet");
    assert!(snippet.contains("\u{2}quokka\u{3}"), "{snippet:?}");
    // Names still match, and a phrase works.
    assert_eq!(hits(&e.a, "notes").await.len(), 1);
    assert_eq!(hits(&e.a, "%22habitat%20survey%22").await.len(), 1);
    assert!(hits(&e.a, "platypus").await.is_empty());
    // Modifiers still apply to content hits.
    let by_bob =
        e.a.search_resp("files", &format!("q=quokka&from={}", e.b.user_id))
            .await
            .expect(200)
            .json();
    assert!(by_bob["items"].as_array().unwrap().is_empty());
    let typed =
        e.a.search_resp("files", "q=quokka&type=snippet")
            .await
            .expect(200)
            .json();
    assert_eq!(typed["items"].as_array().unwrap().len(), 1);
    let has =
        e.a.search_resp("files", &format!("q=quokka&in={}", e.general))
            .await
            .expect(200)
            .json();
    assert_eq!(has["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn markdown_csv_json_html_and_utf16_are_read() {
    let e = env().await;
    let g = &e.general;
    share(
        &e.a,
        g,
        "readme.md",
        "text/markdown",
        b"# Title\n\nSome *emphasis* about marmots.\n".to_vec(),
    )
    .await;
    share(
        &e.a,
        g,
        "table.csv",
        "text/csv",
        b"city,animal\nOslo,lemming\n".to_vec(),
    )
    .await;
    share(
        &e.a,
        g,
        "data.json",
        "application/json",
        br#"{"creature": "axolotl"}"#.to_vec(),
    )
    .await;
    share(
        &e.a,
        g,
        "page.html",
        "text/html",
        b"<!doctype html><html><head><title>Heliotrope</title><style>.hidden_css{color:red}</style></head><body><script>var hidden_js = 1;</script><p>Visible &amp; nice <b>narwhal</b></p></body></html>".to_vec(),
    )
    .await;
    share(
        &e.a,
        g,
        "wide.txt",
        "text/plain",
        utf16("pangolin scales", true),
    )
    .await;
    share(
        &e.a,
        g,
        "wide-be.txt",
        "text/plain",
        utf16("capybara swims", false),
    )
    .await;
    // Valid UTF-8 in the first 8 KiB (what the type is decided from), a
    // Latin-1 byte after it: read lossily.
    let mut latin = b"ocelot crossing ".to_vec();
    latin.extend(std::iter::repeat_n(b' ', 9000));
    latin.extend_from_slice(b"caf");
    latin.push(0xE9);
    latin.extend_from_slice(b" jaguarundi");
    share(&e.a, g, "latin1.txt", "text/plain", latin).await;
    idle(&e.srv).await;
    for word in [
        "marmots",
        "lemming",
        "axolotl",
        "narwhal",
        "heliotrope",
        "pangolin",
        "capybara",
        "ocelot",
        "jaguarundi",
    ] {
        assert_eq!(hits(&e.a, word).await.len(), 1, "{word}");
    }
    for hidden in ["hidden_js", "hidden_css", "script", "doctype"] {
        assert!(hits(&e.a, hidden).await.is_empty(), "{hidden}");
    }
}

#[tokio::test]
async fn pdf_text_is_indexed_and_the_page_count_reported() {
    let e = env().await;
    let f = share(
        &e.a,
        &e.general,
        "report.pdf",
        "application/pdf",
        pdf(&["Intro about pelicans", "Second page about flamingos"]),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "flamingos").await.len(), 1);
    assert_eq!(hits(&e.a, "pelicans").await.len(), 1);
    let j = file_json(&e.b, &f.id).await;
    assert_eq!(j["pages"], 2);
    assert!(j["excerpt"].as_str().unwrap().contains("pelicans"));
    // The same on the message that carries it.
    let h = e.a.history(&e.general, "").await;
    let carried = serde_json::to_value(&h.messages[0].files[0]).unwrap();
    assert_eq!(carried["pages"], 2);
}

#[tokio::test]
async fn office_documents_are_read() {
    let e = env().await;
    let g = &e.general;
    share(
        &e.a,
        g,
        "letter.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        docx("dear walrus"),
    )
    .await;
    share(
        &e.a,
        g,
        "budget.xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        xlsx("tapir invoices"),
    )
    .await;
    share(
        &e.a,
        g,
        "deck.pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        pptx("okapi roadmap"),
    )
    .await;
    idle(&e.srv).await;
    for w in ["walrus", "tapir", "okapi"] {
        assert_eq!(hits(&e.a, w).await.len(), 1, "{w}");
    }
    // Only text parts: content types and workbook files are not text.
    assert!(hits(&e.a, "Types").await.is_empty());
}

#[tokio::test]
async fn text_beyond_the_cap_is_not_indexed() {
    let e = env().await;
    let mut body = b"alphaword ".to_vec();
    body.extend(std::iter::repeat_n(b'x', 300 * 1024));
    body.extend_from_slice(b" omegaword");
    let f = share(&e.a, &e.general, "big.txt", "text/plain", body).await;
    assert_eq!(hits_after_idle(&e, "alphaword").await.len(), 1);
    assert!(hits(&e.a, "omegaword").await.is_empty());
    let j = file_json(&e.a, &f.id).await;
    assert!(j["excerpt"].as_str().unwrap().len() <= 512);
}

#[tokio::test]
async fn hostile_and_broken_files_are_skipped_quietly() {
    let e = env().await;
    let g = &e.general;
    // A zip bomb: a text part that inflates far past the limits.
    let bomb = {
        let big = vec![b' '; 40 * 1024 * 1024];
        let mut doc = b"<w:document><w:t>bombword</w:t>".to_vec();
        doc.extend_from_slice(&big);
        doc.extend_from_slice(b"</w:document>");
        zip_of(&[("word/document.xml", &doc)])
    };
    assert!(bomb.len() < 200_000, "the bomb is small: {}", bomb.len());
    let mime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    share(&e.a, g, "bomb.docx", mime, bomb).await;
    // Too many entries.
    let many: Vec<(String, Vec<u8>)> = (0..3000).map(|n| (format!("p/{n}.txt"), vec![])).collect();
    let refs: Vec<(&str, &[u8])> = many
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    let mut with_text = refs.clone();
    with_text.push(("word/document.xml", b"<w:t>manyword</w:t>"));
    share(&e.a, g, "many.docx", mime, zip_of(&with_text)).await;
    // Malformed, truncated and encrypted PDFs.
    share(
        &e.a,
        g,
        "garbage.pdf",
        "application/pdf",
        b"%PDF-1.4 not really".to_vec(),
    )
    .await;
    let mut cut = pdf(&["truncword page"]);
    cut.truncate(cut.len() / 2);
    share(&e.a, g, "cut.pdf", "application/pdf", cut).await;
    share(&e.a, g, "broken.docx", mime, b"PK\x03\x04 nope".to_vec()).await;
    // A control that is fine.
    share(&e.a, g, "ok.txt", "text/plain", b"controlword".to_vec()).await;
    idle(&e.srv).await;
    assert_eq!(
        hits(&e.a, "controlword").await.len(),
        1,
        "the job class still works"
    );
    for w in ["bombword", "manyword", "truncword"] {
        assert!(hits(&e.a, w).await.is_empty(), "{w}");
    }
    // The files themselves are intact and downloadable.
    let all = hits(&e.a, "bomb").await;
    assert_eq!(all.len(), 1, "the name still matches");
    let id = all[0]["file"]["id"].as_str().unwrap();
    e.a.content_resp(id, "", &[]).await.expect(200);
    let j = file_json(&e.a, id).await;
    assert!(j.get("excerpt").is_none() && j.get("pages").is_none());
}

// ------------------------------------------------------------ 2. visibility

#[tokio::test]
async fn content_hits_follow_the_visibility_of_the_file() {
    let e = env().await;
    let secret = e.a.create_channel("secret", "private", &[]).await;
    let open = e.a.create_channel("open-air", "channel", &[]).await;
    share(
        &e.a,
        &secret.id,
        "s.txt",
        "text/plain",
        b"hidden wombat plan".to_vec(),
    )
    .await;
    share(
        &e.a,
        &open.id,
        "o.txt",
        "text/plain",
        b"public wombat plan".to_vec(),
    )
    .await;
    idle(&e.srv).await;
    // Bob is in neither conversation: the public one is searched, not joined.
    let h = hits(&e.b, "wombat").await;
    assert_eq!(h.len(), 1);
    assert_eq!(h[0]["conversation"], open.id);
    assert_eq!(h[0]["joined"], false);
    // The author sees both.
    assert_eq!(hits(&e.a, "wombat").await.len(), 2);
    // A guest is limited to memberships.
    let ws = e.a.ws.clone();
    let carol = e.srv.client("carol").await;
    e.srv
        .storage()
        .add_workspace_member(&ws, &carol.user_id, "guest")
        .unwrap();
    let carol = e.srv.client("carol").await;
    assert!(hits(&carol, "wombat").await.is_empty());
    e.a.post_json(
        &e.a.wpath(&format!("/conversations/{}/members", open.id)),
        &json!({ "user_ids": [carol.user_id] }),
    )
    .await
    .expect_success();
    let h = hits(&carol, "wombat").await;
    assert_eq!(h.len(), 1);
    assert!(h[0].get("joined").is_none() || h[0]["joined"] == true);
}

// -------------------------------------------------------------- 3. removal

#[tokio::test]
async fn deleting_a_file_or_its_message_removes_the_indexed_text() {
    let e = env().await;
    let f = share(
        &e.a,
        &e.general,
        "one.txt",
        "text/plain",
        b"ibex colony".to_vec(),
    )
    .await;
    let g2 = share(
        &e.a,
        &e.general,
        "two.txt",
        "text/plain",
        b"chamois colony".to_vec(),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "colony").await.len(), 2);
    e.a.delete_file(&f.id).await.expect(204);
    let h = hits(&e.a, "colony").await;
    assert_eq!(h.len(), 1);
    assert_eq!(h[0]["file"]["id"], g2.id);
    let hist = e.a.history(&e.general, "").await;
    let m = hist
        .messages
        .iter()
        .find(|m| !m.files.is_empty() && m.files[0].id == g2.id)
        .unwrap();
    e.a.delete_message(&e.general, m.ts).await.expect_success();
    assert!(hits(&e.a, "colony").await.is_empty());
}

#[tokio::test]
async fn the_retention_purge_removes_the_indexed_text() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let e = env_of(srv).await;
    let f = share(
        &e.a,
        &e.general,
        "old.txt",
        "text/plain",
        b"stoat sighting".to_vec(),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "stoat").await.len(), 1);
    e.a.patch_settings(&json!({ "retention_files_days": 10 }))
        .await
        .expect(200);
    e.srv.advance(&clk, 11 * DAY);
    for _ in 0..200 {
        if e.a.content_resp(&f.id, "", &[]).await.status == 410 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(hits(&e.a, "stoat").await.is_empty());
    let _ = T0;
}

// ------------------------------------------------------------- 4. the switch

#[tokio::test]
async fn the_workspace_switch_purges_and_backfills() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let e = env_of(srv).await;
    let caps = e.a.bootstrap().await.capabilities;
    assert!(caps.iter().any(|c| c == "file_content_search"), "{caps:?}");
    assert_eq!(e.a.settings().await["file_content_search"], true);
    share(
        &e.a,
        &e.general,
        "a.txt",
        "text/plain",
        b"first gecko".to_vec(),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "gecko").await.len(), 1);
    // Off: the index is purged, names still match, new uploads are not read.
    let r =
        e.a.patch_settings(&json!({ "file_content_search": false }))
            .await;
    r.expect(200);
    assert_eq!(r.json()["file_content_search"], false);
    assert!(hits(&e.a, "gecko").await.is_empty());
    assert_eq!(hits(&e.a, "a.txt").await.len(), 1);
    share(
        &e.a,
        &e.general,
        "b.txt",
        "text/plain",
        b"second iguana".to_vec(),
    )
    .await;
    idle(&e.srv).await;
    assert!(hits(&e.a, "iguana").await.is_empty());
    // Only an administrator changes it.
    e.b.patch_settings(&json!({ "file_content_search": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // On again: housekeeping queues the files in bounded batches.
    e.a.patch_settings(&json!({ "file_content_search": true }))
        .await
        .expect(200);
    e.srv.advance(&clk, 3700);
    for _ in 0..300 {
        idle(&e.srv).await;
        if hits(&e.a, "iguana").await.len() == 1 && hits(&e.a, "gecko").await.len() == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the backfill did not index the files");
}

// ------------------------------------------------------------ 5. previews

async fn put_preview(c: &Client, id: &str, bytes: Vec<u8>) -> common::http::Resp {
    c.send(
        reqwest::Method::PUT,
        &c.wpath(&format!("/files/{id}/preview")),
        Some(bytes),
    )
    .await
}

async fn get_preview(c: &Client, id: &str) -> common::http::Resp {
    c.get(&c.wpath(&format!("/files/{id}/preview"))).await
}

#[tokio::test]
async fn the_uploader_attaches_a_preview_that_is_re_encoded() {
    let e = env().await;
    let pdf_file = share(
        &e.a,
        &e.general,
        "doc.pdf",
        "application/pdf",
        pdf(&["preview page"]),
    )
    .await;
    assert!(
        file_json(&e.a, &pdf_file.id)
            .await
            .get("preview_image")
            .is_none()
    );
    // A 1500 by 600 JPEG: the stored copy is shrunk to 1280 wide and re-encoded.
    let src = jpeg_with_orientation(1500, 600, 1);
    let r = retry_unavailable("the preview", || {
        put_preview(&e.a, &pdf_file.id, src.clone())
    })
    .await;
    r.expect(200);
    let j = r.json();
    assert_eq!(j["preview_image"]["width"], 1280);
    assert_eq!(j["preview_image"]["height"], 512);
    let got = get_preview(&e.b, &pdf_file.id).await;
    got.expect(200);
    assert_eq!(got.headers.get("content-type").unwrap(), "image/jpeg");
    assert_ne!(got.body, src, "client bytes are not served as they are");
    let img = image::load_from_memory(&got.body).unwrap();
    assert_eq!((img.width(), img.height()), (1280, 512));
    // Visible on the file object and in the message.
    assert_eq!(
        file_json(&e.b, &pdf_file.id).await["preview_image"]["width"],
        1280
    );
    // Replaceable by the uploader only.
    put_preview(&e.b, &pdf_file.id, png(10, 10))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r2 = retry_unavailable("the second preview", || {
        put_preview(&e.a, &pdf_file.id, png(100, 50))
    })
    .await;
    r2.expect(200);
    let img = image::load_from_memory(&get_preview(&e.a, &pdf_file.id).await.body).unwrap();
    assert_eq!((img.width(), img.height()), (100, 50));
    // Gone with the file.
    e.a.delete_file(&pdf_file.id).await.expect(204);
    let gone = get_preview(&e.a, &pdf_file.id).await;
    assert!(matches!(gone.status, 404 | 410), "{}", gone.status);
}

#[tokio::test]
async fn a_preview_must_be_an_image_and_the_file_must_be_the_callers() {
    let e = env().await;
    let v =
        e.a.upload(
            "clip.mp4",
            "video/mp4",
            b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom".to_vec(),
        )
        .await;
    // Not an image.
    put_preview(&e.a, &v.id, b"just text".to_vec())
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    put_preview(&e.a, &v.id, vec![])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // A decoding bomb.
    put_preview(&e.a, &v.id, common::files_search::bomb_png(20_000, 20_000))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Another person's file is not even visible; an unknown file is missing.
    put_preview(&e.b, &v.id, png(8, 8))
        .await
        .expect_error(404, ErrorCode::NotFound);
    put_preview(&e.a, "f_nope", png(8, 8))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Images have thumbnails already.
    let i = e.a.upload("p.png", "image/png", png(8, 8)).await;
    put_preview(&e.a, &i.id, png(8, 8))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    // Only a completed file takes one.
    let t: UploadTicket =
        e.a.create_file_resp("x.pdf", "application/pdf", 5, None)
            .await
            .expect(201)
            .typed();
    put_preview(&e.a, &t.file.id, png(8, 8))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // A read-only token may not write.
    let ro =
        e.a.make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
            .await
            .expect(201)
            .json();
    let ro = Client::new(&e.srv.base, ro["token"].as_str().unwrap()).await;
    put_preview(&ro, &v.id, png(8, 8))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // No preview yet: 404.
    get_preview(&e.a, &v.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn previews_count_in_the_quota() {
    let srv = TestServer::start_with(common::http::Opts {
        tweak: Box::new(|c| c.file_quota_bytes = Some(40_000)),
        ..common::http::Opts::default()
    })
    .await;
    let e = env_of(srv).await;
    let f =
        e.a.upload("d.pdf", "application/pdf", pdf(&["quota"]))
            .await;
    let before = e.a.get(&e.a.wpath("/storage")).await.expect(200).json()["bytes_used"]
        .as_u64()
        .unwrap();
    put_preview(&e.a, &f.id, png(60, 60)).await.expect(200);
    let after = e.a.get(&e.a.wpath("/storage")).await.expect(200).json()["bytes_used"]
        .as_u64()
        .unwrap();
    assert!(after > before, "{before} -> {after}");
    // A preview that does not fit is refused.
    let big: Vec<u8> = {
        let img = image::RgbImage::from_fn(300, 300, |x, y| {
            image::Rgb([
                (x * 7 % 251) as u8,
                (y * 13 % 241) as u8,
                ((x * y) % 239) as u8,
            ])
        });
        let mut out = std::io::Cursor::new(vec![]);
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    };
    assert!(big.len() > 40_000);
    let e2 = put_preview(&e.a, &f.id, big).await;
    assert_eq!(e2.status, 413);
    // Deleting the file gives the bytes back.
    e.a.delete_file(&f.id).await.expect(204);
    let end = e.a.get(&e.a.wpath("/storage")).await.expect(200).json()["bytes_used"]
        .as_u64()
        .unwrap();
    assert_eq!(end, 0);
}

#[tokio::test]
async fn text_files_report_an_excerpt() {
    let e = env().await;
    let f =
        e.a.upload(
            "long.txt",
            "text/plain",
            format!("start {}", "word ".repeat(500)).into_bytes(),
        )
        .await;
    idle(&e.srv).await;
    let j = file_json(&e.a, &f.id).await;
    let ex = j["excerpt"].as_str().expect("an excerpt");
    assert!(ex.starts_with("start word"));
    assert!(ex.chars().count() <= 300, "{}", ex.len());
    assert!(j.get("pages").is_none());
    let _: Message =
        e.a.post_with_files(&e.general, "x", &[&f.id])
            .await
            .expect(201)
            .typed();
}

// ------------------------------------------------- 6. limits of the reader

fn never() -> bool {
    false
}

fn ex(
    bytes: &[u8],
    mime: &str,
    name: &str,
    lim: &Limits,
) -> Result<parla_server::extract::Extracted, Skip> {
    extract_with(bytes, mime, name, &never, lim)
}

#[test]
fn the_reader_enforces_input_and_text_caps() {
    let lim = Limits {
        input: 100,
        ..Limits::default()
    };
    assert_eq!(
        ex(&[b'a'; 200], "text/plain", "a.txt", &lim),
        Err(Skip::TooLarge)
    );
    let lim = Limits {
        text: 50,
        ..Limits::default()
    };
    let text = "\u{e9}t\u{e9} ".repeat(200);
    let got = ex(text.as_bytes(), "text/plain", "a.txt", &lim).unwrap();
    assert!(
        got.text.len() <= 50 && !got.text.is_empty(),
        "{}",
        got.text.len()
    );
    assert!(got.text.is_char_boundary(got.text.len()));
    // Whitespace folds, markers and control characters are dropped.
    let got = ex(
        b"a \n\t b\x02c\x03 d",
        "text/plain",
        "a.txt",
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(got.text, "a b c d");
    // Binary and images are not text.
    assert_eq!(
        ex(
            &[0, 1, 2, 3],
            "application/octet-stream",
            "x.bin",
            &Limits::default()
        ),
        Err(Skip::Unsupported)
    );
    assert_eq!(
        ex(b"GIF89a", "image/gif", "x.gif", &Limits::default()),
        Err(Skip::Unsupported)
    );
}

#[test]
fn the_reader_enforces_the_zip_limits() {
    let part = |n: usize| "<w:t>x</w:t>".repeat(n);
    let doc = |n: usize| {
        let body = part(n);
        zip_of(&[("word/document.xml", body.as_bytes())])
    };
    // Entries listed.
    let five = zip_of(&[
        ("word/document.xml", b"<w:t>x</w:t>"),
        ("a", b""),
        ("b", b""),
        ("c", b""),
        ("d", b""),
    ]);
    let lim = Limits {
        zip_entries: 3,
        ..Limits::default()
    };
    assert_eq!(
        ex(&five, "application/zip", "a.docx", &lim),
        Err(Skip::Bomb)
    );
    // One entry's inflated size.
    let lim = Limits {
        entry_bytes: 1000,
        ..Limits::default()
    };
    assert_eq!(
        ex(&doc(500), "application/zip", "a.docx", &lim),
        Err(Skip::Bomb)
    );
    // The sum of the entries read.
    let slide = |n: &str| format!("<a:t>{n}</a:t>").repeat(150);
    let (s1, s2, s3) = (slide("a"), slide("b"), slide("c"));
    let deck = zip_of(&[
        ("ppt/presentation.xml", b"<p/>"),
        ("ppt/slides/slide1.xml", s1.as_bytes()),
        ("ppt/slides/slide2.xml", s2.as_bytes()),
        ("ppt/slides/slide3.xml", s3.as_bytes()),
    ]);
    let lim = Limits {
        entry_bytes: 2000,
        total_bytes: 3000,
        ..Limits::default()
    };
    assert_eq!(s1.len() * 3, 5400, "{}", s1.len());
    assert_eq!(
        ex(&deck, "application/zip", "d.pptx", &lim),
        Err(Skip::Bomb)
    );
    // Within the limits it reads.
    let ok = Limits {
        entry_bytes: 2000,
        total_bytes: 9000,
        ..Limits::default()
    };
    assert!(ex(&deck, "application/zip", "d.pptx", &ok).is_ok());
    // The compression ratio.
    let zeros = zip_of(&[("word/document.xml", &vec![b' '; 50_000])]);
    let lim = Limits {
        ratio: 10,
        ratio_min_bytes: 100,
        ..Limits::default()
    };
    assert_eq!(
        ex(&zeros, "application/zip", "z.docx", &lim),
        Err(Skip::Bomb)
    );
    // Parts read: only the first ones.
    let lim = Limits {
        zip_parts: 1,
        ..Limits::default()
    };
    let got = ex(&deck, "application/zip", "d.pptx", &lim).unwrap();
    assert!(got.text.starts_with("aaa") && !got.text.contains('b'));
    // Not an office file, and a damaged one.
    let plain = zip_of(&[("readme.txt", b"hello")]);
    assert_eq!(
        ex(&plain, "application/zip", "a.zip", &Limits::default()),
        Err(Skip::Unsupported)
    );
    assert_eq!(
        ex(
            b"PK\x03\x04junk",
            "application/zip",
            "a.zip",
            &Limits::default()
        ),
        Err(Skip::Malformed)
    );
    // OpenDocument text.
    let odt = zip_of(&[
        ("mimetype", b"application/vnd.oasis.opendocument.text"),
        ("content.xml", b"<office:document-content><text:p>odd <text:span>platypus</text:span></text:p></office:document-content>"),
    ]);
    assert_eq!(
        ex(&odt, "application/zip", "a.odt", &Limits::default())
            .unwrap()
            .text,
        "odd platypus"
    );
}

#[test]
fn the_zip_entry_count_is_checked_before_the_directory_is_parsed() {
    // A small zip whose end record claims 60 000 entries: the claim alone is
    // refused (the directory is never read), not reported as damaged.
    let mut z = zip_of(&[("word/document.xml", b"<w:t>x</w:t>")]);
    let eocd = z.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    z[eocd + 8..eocd + 10].copy_from_slice(&60_000u16.to_le_bytes());
    z[eocd + 10..eocd + 12].copy_from_slice(&60_000u16.to_le_bytes());
    assert_eq!(
        ex(&z, "application/zip", "a.docx", &Limits::default()),
        Err(Skip::Bomb)
    );
    // The same zip, honest, is read.
    let ok = zip_of(&[("word/document.xml", b"<w:t>x</w:t>")]);
    assert!(ex(&ok, "application/zip", "a.docx", &Limits::default()).is_ok());
}

#[test]
fn the_reader_enforces_the_pdf_limits() {
    let four = pdf(&["page one", "page two", "page three", "page four"]);
    let lim = Limits {
        pdf_pages: 2,
        ..Limits::default()
    };
    let got = ex(&four, "application/pdf", "a.pdf", &lim).unwrap();
    assert_eq!(got.pages, Some(4), "the count is still reported");
    assert!(
        got.text.contains("two") && !got.text.contains("three"),
        "{}",
        got.text
    );
    let lim = Limits {
        pdf_objects: 3,
        ..Limits::default()
    };
    assert_eq!(ex(&four, "application/pdf", "a.pdf", &lim), Err(Skip::Bomb));
    let streams = b"%PDF-1.5 /ObjStm /ObjStm /ObjStm";
    let lim = Limits {
        pdf_object_streams: 2,
        ..Limits::default()
    };
    assert_eq!(
        ex(streams, "application/pdf", "a.pdf", &lim),
        Err(Skip::Bomb)
    );
    // A page whose content inflates past the limit is left out.
    let bomb = {
        use lopdf::{Document, Object, Stream, dictionary};
        use std::io::Write as _;
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(b"BT /F1 12 Tf (zip) Tj ET").unwrap();
        enc.write_all(&vec![b' '; 3 * 1024 * 1024]).unwrap();
        let packed = enc.finish().unwrap();
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let c = doc.add_object(Stream::new(dictionary! {"Filter" => "FlateDecode"}, packed));
        let p = doc.add_object(
            dictionary! {"Type" => "Page", "Parent" => pages, "Contents" => c,
            "MediaBox" => vec![0.into(), 0.into(), 10.into(), 10.into()]},
        );
        doc.objects.insert(
            pages,
            Object::Dictionary(
                dictionary! {"Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1},
            ),
        );
        let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages});
        doc.trailer.set("Root", cat);
        let mut out = vec![];
        doc.save_to(&mut out).unwrap();
        out
    };
    let lim = Limits {
        pdf_stream: 1024 * 1024,
        ..Limits::default()
    };
    let got = ex(&bomb, "application/pdf", "a.pdf", &lim).unwrap();
    assert!(got.text.trim().is_empty(), "the bomb page is skipped");
    assert_eq!(got.pages, Some(1));
    // Damaged and encrypted files are skips.
    assert_eq!(
        ex(
            b"%PDF-1.4 junk",
            "application/pdf",
            "a.pdf",
            &Limits::default()
        ),
        Err(Skip::Malformed)
    );
    let enc = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>endobj\n4 0 obj<</Filter/Standard/V 1/R 2/O(aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)/U(bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb)/P -4>>endobj\ntrailer<</Root 1 0 R/Size 5/Encrypt 4 0 R/ID[(a)(b)]>>\n%%EOF";
    assert!(ex(enc, "application/pdf", "a.pdf", &Limits::default()).is_err());
}

/// A PDF whose one object stream lists `members` ids that all point at the
/// same offset, where a big array starts (the shape that makes a naive reader
/// parse one copy per id). The stream type name is written with an escape.
fn hostile_objstm_pdf(members: usize, array_bytes: usize) -> Vec<u8> {
    objstm_pdf(members, array_bytes, 0)
}

/// [`hostile_objstm_pdf`] with member `k` at offset `k * step` of the data.
fn objstm_pdf(members: usize, array_bytes: usize, step: usize) -> Vec<u8> {
    use std::io::Write as _;
    let mut header = String::new();
    for k in 0..members {
        header.push_str(&format!("{} {} ", 100 + k, k * step));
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
fn a_pdf_object_stream_with_repeated_offsets_is_refused_before_parsing() {
    // Small enough to be harmless even when nothing refuses it: the
    // refusal must come from looking at the header, not from a crash.
    let small = hostile_objstm_pdf(1000, 8 * 1024);
    assert_eq!(
        ex(&small, "application/pdf", "a.pdf", &Limits::default()),
        Err(Skip::Bomb)
    );
}

#[test]
fn the_full_size_hostile_pdf_is_refused_before_parsing() {
    // About 1000 ids over one 3.9 MiB array: runs the process out of memory
    // when it reaches the PDF library.
    let big = hostile_objstm_pdf(1000, 3_900_000);
    assert_eq!(
        ex(&big, "application/pdf", "a.pdf", &Limits::default()),
        Err(Skip::Bomb)
    );
}

#[test]
fn an_object_stream_that_hides_its_type_is_checked_too() {
    // The library takes any stream an xref entry points at for an object
    // stream, so the check keys on `/First`, not on `/Type /ObjStm`.
    let mut small = hostile_objstm_pdf(1000, 8 * 1024);
    let at = small
        .windows(14)
        .position(|w| w == b"/Type/Obj#53tm")
        .unwrap();
    small[at..at + 14].copy_from_slice(b"/Foo/Bar      ");
    assert_eq!(
        ex(&small, "application/pdf", "a.pdf", &Limits::default()),
        Err(Skip::Bomb)
    );
}

#[test]
fn an_object_stream_with_too_many_members_is_refused() {
    // Distinct, ordinary offsets: only the count is wrong.
    let many = objstm_pdf(5_000, 2 * 5_000 + 2, 2);
    assert_eq!(
        ex(&many, "application/pdf", "a.pdf", &Limits::default()),
        Err(Skip::Bomb)
    );
}

#[test]
fn a_pdf_with_ordinary_object_streams_is_still_read() {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
    );
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let c = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 700 Td (modern otters) Tj ET".to_vec(),
    ));
    let p = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "Contents" => c, "Resources" => res,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
    });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => vec![p.into()], "Count" => 1}),
    );
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    let mut out = vec![];
    doc.save_modern(&mut out).unwrap();
    assert!(
        out.windows(7).any(|w| w == b"/ObjStm"),
        "the file really has object streams"
    );
    let got = ex(&out, "application/pdf", "a.pdf", &Limits::default()).unwrap();
    assert!(got.text.contains("modern otters"), "{}", got.text);
}

#[test]
fn the_reader_checks_the_stop_callback() {
    let stop = || true;
    let doc = docx("stop me");
    assert_eq!(
        extract(&doc, "application/zip", "a.docx", &stop),
        Err(Skip::Stopped)
    );
    assert_eq!(
        extract(&pdf(&["x"]), "application/pdf", "a.pdf", &stop),
        Err(Skip::Stopped)
    );
    // A long HTML document is abandoned while it is scanned.
    let html = format!("<p>{}</p>", "word ".repeat(100_000));
    assert_eq!(
        extract(html.as_bytes(), "text/html", "a.html", &stop),
        Err(Skip::Stopped)
    );
}

// ------------------------------------------- 7. panics and runaway parsers

#[tokio::test]
async fn a_parser_panic_marks_the_file_not_indexable_and_the_job_class_goes_on() {
    let e = env().await;
    set_test_hook(Some(TestHook {
        name: "panics.txt".into(),
        budget: Duration::from_secs(30),
        run: std::sync::Arc::new(|| panic!("a parser bug")),
    }));
    let f = share(
        &e.a,
        &e.general,
        "panics.txt",
        "text/plain",
        b"panicword".to_vec(),
    )
    .await;
    share(
        &e.a,
        &e.general,
        "fine.txt",
        "text/plain",
        b"fineword".to_vec(),
    )
    .await;
    idle(&e.srv).await;
    assert_eq!(hits(&e.a, "fineword").await.len(), 1);
    assert!(hits(&e.a, "panicword").await.is_empty());
    assert!(file_json(&e.a, &f.id).await.get("excerpt").is_none());
    // It is not retried: the queue is empty and stays so.
    assert_eq!(sql(&*e.srv.storage()).jobs_of_kind("file_text").unwrap(), 0);
    set_test_hook(None);
}

#[tokio::test]
async fn a_runaway_parser_times_out_and_does_not_block_other_work() {
    let e = env().await;
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    set_test_hook(Some(TestHook {
        name: "runaway.txt".into(),
        budget: Duration::from_millis(100),
        run: std::sync::Arc::new(move || {
            let _ = held.lock().unwrap().recv();
        }),
    }));
    let f = share(
        &e.a,
        &e.general,
        "runaway.txt",
        "text/plain",
        b"runawayword".to_vec(),
    )
    .await;
    // The job gives up after its budget although the thread still runs.
    idle(&e.srv).await;
    assert!(hits(&e.a, "runawayword").await.is_empty());
    assert!(file_json(&e.a, &f.id).await.get("excerpt").is_none());
    // Other classes of work are not held: the file is still downloadable and
    // an upload completes while the runaway thread is alive.
    let other = share(
        &e.a,
        &e.general,
        "after.txt",
        "text/plain",
        b"afterword".to_vec(),
    )
    .await;
    e.a.content_resp(&other.id, "", &[]).await.expect(200);
    // Once the thread ends the next extraction goes through (one at a time).
    release.send(()).unwrap();
    for _ in 0..600 {
        idle(&e.srv).await;
        if hits(&e.a, "afterword").await.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(hits(&e.a, "afterword").await.len(), 1);
    set_test_hook(None);
}

// ------------------------------------------------------- 8. export and import

fn parla(data: &Path, args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
        .env_clear()
        .current_dir(data.parent().unwrap())
        .env("PARLA_SERVER_DATA_DIR", data)
        .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
        .args(args)
        .output()
        .expect("run parla-server");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[tokio::test]
async fn an_imported_file_is_read_again_and_the_text_is_not_exported() {
    if common::pg::sqlite_only("it runs the command line on the data directory") {
        return;
    }
    let e = env().await;
    share(
        &e.a,
        &e.general,
        "zoo.txt",
        "text/plain",
        b"zebra stripes".to_vec(),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "zebra").await.len(), 1);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.tar");
    let (code, err) = parla(e.srv.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    // The extracted text is derived data: it is not in the archive.
    let raw = std::fs::read(&archive).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("excerpt"));
    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let (code, err) = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let c = rusqlite::Connection::open(dst_dir.join("org.db")).unwrap();
    c.execute("UPDATE users SET deactivated = 0", []).unwrap();
    drop(c);
    let p: PathBuf = dst_dir.clone();
    let dst = TestServer::start_with(Opts {
        tweak: Box::new(move |c| c.data_dir = p),
        ..Opts::default()
    })
    .await;
    let a = dst.client("alice").await;
    for _ in 0..600 {
        idle(&dst).await;
        if hits(&a, "zebra").await.len() == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the imported file was not read again");
}

// ------------------------------------------- object stream checks

fn zlib(b: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(b).unwrap();
    enc.finish().unwrap()
}

fn deflate(b: &[u8]) -> Vec<u8> {
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    enc.write_all(b).unwrap();
    enc.finish().unwrap()
}

/// Plain object stream data: `members` pairs with offsets `k * step`, then
/// one array of `array_bytes` bytes. Returns the header length and the data.
fn plain_objstm(members: usize, step: usize, array_bytes: usize) -> (usize, Vec<u8>) {
    let mut header = String::new();
    for k in 0..members {
        header.push_str(&format!("{} {} ", 100 + k, k * step));
    }
    let mut body = header.clone().into_bytes();
    body.push(b'[');
    body.extend(std::iter::repeat_n(*b"0 ", array_bytes / 2).flatten());
    body.push(b']');
    (header.len(), body)
}

/// A PDF with the given streams (`dictionary text`, `data`) as objects 4..,
/// and `trailer` entries.
fn raw_pdf(streams: &[(String, Vec<u8>)], trailer: &str) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 10 10]>>endobj\n".to_vec();
    for (k, (dict, data)) in streams.iter().enumerate() {
        out.extend_from_slice(
            format!("{} 0 obj<<{dict}/Length {}>>\nstream\n", 4 + k, data.len()).as_bytes(),
        );
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream\nendobj\n");
    }
    out.extend_from_slice(
        format!(
            "trailer<</Root 1 0 R/Size {}{trailer}>>\n%%EOF",
            4 + streams.len()
        )
        .as_bytes(),
    );
    out
}

fn pre_with(b: &[u8], lim: &Limits) -> Result<(), Skip> {
    precheck_pdf(b, &|| false, lim)
}

fn pre(b: &[u8]) -> Result<(), Skip> {
    pre_with(b, &Limits::default())
}

/// A hostile object stream (every member at offset 0, one 8 KiB array),
/// packed by `pack`, with `extra` dictionary text after `/First`.
fn hostile_stream(filter: &str, extra: &str, pack: impl Fn(&[u8]) -> Vec<u8>) -> Vec<u8> {
    let (h, plain) = plain_objstm(1000, 0, 8 * 1024);
    raw_pdf(
        &[(
            format!("/Type/ObjStm/N 1000/First {h}{extra}/Filter{filter}"),
            pack(&plain),
        )],
        "",
    )
}

#[test]
fn an_object_stream_with_a_filter_the_check_cannot_follow_is_refused() {
    // Brotli is decoded by the library; the check does not read it.
    let f = hostile_stream("/BrotliDecode", "", zlib);
    assert!(pre(&f).is_err());
    // Two flates: the library inflates twice, the check would inflate once.
    let f = hostile_stream("[/FlateDecode /FlateDecode]", "", |p| zlib(&zlib(p)));
    assert!(pre(&f).is_err());
    // No filter at all is not one Flate either.
    let (h, plain) = plain_objstm(2, 5, 100);
    let f = raw_pdf(&[(format!("/Type/ObjStm/N 2/First {h}"), plain)], "");
    assert!(pre(&f).is_err());
    // A predictor changes the decoding.
    let (h, plain) = plain_objstm(2, 5, 100);
    let f = raw_pdf(
        &[(
            format!("/Type/ObjStm/N 2/First {h}/Filter/FlateDecode/DecodeParms<</Predictor 12>>"),
            zlib(&plain),
        )],
        "",
    );
    assert!(pre(&f).is_err());
}

#[test]
fn an_object_stream_the_check_cannot_inflate_is_refused_not_skipped() {
    // A bad zlib header with empty output: the library retries it as raw
    // deflate behind the first two bytes.
    let f = hostile_stream("/FlateDecode", "", |p| {
        let mut v = vec![0u8, 0u8];
        v.extend(deflate(p));
        v
    });
    assert!(pre(&f).is_err());
}

#[test]
fn an_encrypted_pdf_is_refused_before_the_object_streams_are_read() {
    let (h, plain) = plain_objstm(2, 5, 100);
    let f = raw_pdf(
        &[(
            format!("/Type/ObjStm/N 2/First {h}/Filter/FlateDecode"),
            zlib(&plain),
        )],
        "/Encrypt 9 0 R",
    );
    assert_eq!(pre(&f), Err(Skip::Encrypted));
    // Written with an escape.
    let g = raw_pdf(&[], "/Encr#79pt 9 0 R");
    assert_eq!(pre(&g), Err(Skip::Encrypted));
}

#[test]
fn strings_and_long_dictionaries_do_not_hide_an_object_stream() {
    let f = hostile_stream("/FlateDecode", "/Foo(endobj)", zlib);
    assert_eq!(pre(&f), Err(Skip::Bomb));
    let f = hostile_stream("/FlateDecode", "/Foo(stream)/Bar<6566>", zlib);
    assert_eq!(pre(&f), Err(Skip::Bomb));
    let pad = format!("/Pad({})", "x".repeat(70_000));
    let f = hostile_stream("/FlateDecode", &pad, zlib);
    assert_eq!(pre(&f), Err(Skip::Bomb));
    // Nested, with a comment.
    let f = hostile_stream(
        "/FlateDecode",
        "/Nest<</A[(endobj)<<>>]>>%endobj stream\n",
        zlib,
    );
    assert_eq!(pre(&f), Err(Skip::Bomb));
    // A `/First` the check cannot place inside a dictionary is refused.
    let f = raw_pdf(&[], "/Foo/First");
    assert!(pre(&f).is_err());
}

#[test]
fn the_work_budget_is_shared_by_all_object_streams() {
    // Each stream alone is fine; together they are over the budget.
    let lim = Limits {
        pdf_objstm_work: 30_000,
        ..Limits::default()
    };
    let one = |k: usize| {
        let (h, plain) = plain_objstm(20, 10, 1000);
        (format!("/Type/ObjStm/N 20/First {h}/Filter/FlateDecode"), {
            let _ = k;
            zlib(&plain)
        })
    };
    assert_eq!(pre_with(&raw_pdf(&[one(0)], ""), &lim), Ok(()));
    let three = raw_pdf(&[one(0), one(1), one(2)], "");
    assert_eq!(pre_with(&three, &lim), Err(Skip::Bomb));
}

#[test]
fn the_number_of_compressed_objects_is_bounded_across_streams() {
    let lim = Limits {
        pdf_objects: 30,
        ..Limits::default()
    };
    let one = || {
        let (h, plain) = plain_objstm(20, 10, 200);
        (
            format!("/Type/ObjStm/N 20/First {h}/Filter/FlateDecode"),
            zlib(&plain),
        )
    };
    assert_eq!(pre_with(&raw_pdf(&[one()], ""), &lim), Ok(()));
    assert_eq!(
        pre_with(&raw_pdf(&[one(), one()], ""), &lim),
        Err(Skip::Bomb)
    );
}

#[test]
fn a_file_full_of_candidates_looks_at_stop_while_scanning() {
    let f = format!("%PDF-1.5\n{}", "/First ".repeat(3_000));
    assert_eq!(
        precheck_pdf(f.as_bytes(), &|| true, &Limits::default()),
        Err(Skip::Stopped)
    );
}

/// A classic file (cross-reference table, plain objects) with an outline
/// tree, whose `/First` and `/Last` are ordinary entries.
fn classic_pdf_with_outlines(text: &str) -> Vec<u8> {
    let content = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
    let objs = [
        "<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>/MediaBox[0 0 612 792]>>".to_owned(),
        format!("<</Length {}>>\nstream\n{content}\nendstream", content.len()),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_owned(),
        "<</Type/Outlines/First 7 0 R/Last 7 0 R/Count 1>>".to_owned(),
        "<</Title(One \\(1\\))/Parent 6 0 R/Dest[3 0 R/Fit]>>".to_owned(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = vec![];
    for (k, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", k + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A PDF written the modern way (xref stream, objects in object streams)
/// with `n` pages, an information dictionary and an outline.
fn modern_pdf(n: usize) -> Vec<u8> {
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica"},
    );
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids: Vec<Object> = vec![];
    for k in 0..n {
        let c = doc.add_object(Stream::new(
            dictionary! {},
            format!("BT /F1 12 Tf 72 700 Td (otter page {k}) Tj ET").into_bytes(),
        ));
        let p = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => c, "Resources" => res,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(p.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => n as i64}),
    );
    let item = doc.new_object_id();
    let outlines = doc.add_object(
        dictionary! {"Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1},
    );
    doc.objects.insert(
        item,
        Object::Dictionary(
            dictionary! {"Title" => Object::string_literal("One"), "Parent" => outlines},
        ),
    );
    let info = doc.add_object(dictionary! {"Producer" => Object::string_literal("tool 1.0")});
    let cat = doc
        .add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id, "Outlines" => outlines});
    doc.trailer.set("Root", cat);
    doc.trailer.set("Info", info);
    let mut out = vec![];
    doc.save_modern(&mut out).unwrap();
    out
}

#[test]
fn ordinary_pdfs_from_common_tools_are_still_read() {
    let small = modern_pdf(3);
    assert!(small.windows(7).any(|w| w == b"/ObjStm"));
    let got = ex(&small, "application/pdf", "a.pdf", &Limits::default()).unwrap();
    assert!(got.text.contains("otter page 2"), "{}", got.text);
    assert_eq!(got.pages, Some(3));
    // Many pages: several members per object stream.
    let big = modern_pdf(80);
    assert!(big.windows(7).any(|w| w == b"/ObjStm"));
    assert_eq!(pre(&big), Ok(()));
    let got = ex(&big, "application/pdf", "a.pdf", &Limits::default()).unwrap();
    assert!(got.text.contains("otter page 79"), "{}", got.text);
    assert_eq!(got.pages, Some(80));
    // A classic file with an outline tree.
    let classic = classic_pdf_with_outlines("classic heron");
    let got = ex(&classic, "application/pdf", "a.pdf", &Limits::default()).unwrap();
    assert!(got.text.contains("classic heron"), "{}", got.text);
}

#[tokio::test]
async fn the_uploader_or_an_admin_edits_a_file_title() {
    use common::files_search::png;
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    assert!(
        b.bootstrap()
            .await
            .capabilities
            .contains(&"file_titles".to_owned())
    );
    let ch = a
        .create_channel("designs", "channel", &[&b.user_id, &c.user_id])
        .await;
    let f = b.upload("shot.png", "image/png", png(8, 8)).await;
    b.post_resp(&ch.id, &json!({"text": "see", "files": [f.id]}))
        .await
        .expect(201);
    let mut wc = c.live().await;
    let path = |c: &Client| c.wpath(&format!("/files/{}", f.id));
    let r = b
        .patch_json(&path(&b), &json!({"title": "Quarterly mockup"}))
        .await
        .expect(200)
        .json();
    assert_eq!(r["title"], "Quarterly mockup");
    let evs = events_of(&quiet(&mut wc).await);
    assert!(has(&evs, "file_updated"), "{evs:?}");
    assert!(has(&evs, "message_updated"));
    assert_eq!(
        c.file_meta(&f.id).await.expect(200).json()["title"],
        "Quarterly mockup"
    );
    // The new title is searchable.
    let hits = b
        .get(&b.wpath("/search/files?q=mockup"))
        .await
        .expect(200)
        .json();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1, "{hits}");
    // Someone who only sees the file may not edit it; an admin may.
    c.patch_json(&path(&c), &json!({"title": "nope"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_json(&path(&a), &json!({"title": null}))
        .await
        .expect(200);
    assert!(b.file_meta(&f.id).await.json().get("title").is_none());
    // Bad titles.
    for bad in [
        json!({"title": ""}),
        json!({"title": "x".repeat(201)}),
        json!({"title": "a\nb"}),
        json!({}),
    ] {
        b.patch_json(&path(&b), &bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Someone who cannot see the file does not learn it exists.
    let sec = a.create_channel("hidden", "private", &[]).await;
    let g = a.upload("secret.png", "image/png", png(8, 8)).await;
    a.post_resp(&sec.id, &json!({"text": "s", "files": [g.id]}))
        .await
        .expect(201);
    b.patch_json(
        &b.wpath(&format!("/files/{}", g.id)),
        &json!({"title": "x"}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // A deleted file is gone.
    b.delete(&path(&b)).await.expect(204);
    b.patch_json(&path(&b), &json!({"title": "x"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_file_idempotency_key_belongs_to_one_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await
        .expect(201)
        .json();
    let l = a.on(labs["id"].as_str().unwrap());
    let one: UploadTicket = a
        .create_file_resp("k.txt", "text/plain", 3, Some("key-1"))
        .await
        .expect(201)
        .typed();
    let two: UploadTicket = l
        .create_file_resp("k.txt", "text/plain", 3, Some("key-1"))
        .await
        .expect(201)
        .typed();
    assert_ne!(one.file.id, two.file.id);
    // Within a workspace the key still replays.
    let again: UploadTicket = a
        .create_file_resp("k.txt", "text/plain", 3, Some("key-1"))
        .await
        .typed();
    assert_eq!(again.file.id, one.file.id);
}

#[tokio::test]
async fn a_file_shared_in_many_messages_is_indexed_once() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let general = a.conversation("general").await.id;
    let secret = a.create_channel("quiet-room", "private", &[]).await.id;
    let f = a
        .upload("ledger.txt", "text/plain", b"the okapi ledger".to_vec())
        .await;
    for conv in [&general, &general, &secret] {
        a.post_with_files(conv, "", &[&f.id]).await.expect(201);
    }
    let st = srv.storage();
    until_holds("the text to be read", || {
        sql(&*st)
            .file_text_state(&f.id)
            .unwrap()
            .is_some_and(|s| s.0 == "indexed")
    })
    .await;
    // One document for the file, however many messages carry it.
    assert_eq!(sql(&*st).search_docs_of_file(&f.id).unwrap(), 1);
    // Every carrying message is still a hit for its viewers: content, name,
    // and both together.
    assert_eq!(hits(&a, "okapi").await.len(), 3);
    assert_eq!(hits(&a, "ledger").await.len(), 3);
    assert_eq!(hits(&a, "ledger%20okapi").await.len(), 3);
    // Visibility is that of the carrier: Bob is not in the private room.
    let seen = hits(&b, "okapi").await;
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|h| h["conversation"] == general));
    // Removing carriers keeps the document until the last one goes.
    let hist = a.history(&general, "").await;
    for m in hist.messages.iter().filter(|m| !m.files.is_empty()) {
        a.delete_message(&general, m.ts).await.expect_success();
    }
    assert_eq!(hits(&a, "okapi").await.len(), 1);
    assert_eq!(sql(&*st).search_docs_of_file(&f.id).unwrap(), 1);
    let hist = a.history(&secret, "").await;
    for m in hist.messages.iter().filter(|m| !m.files.is_empty()) {
        a.delete_message(&secret, m.ts).await.expect_success();
    }
    assert!(hits(&a, "okapi").await.is_empty());
    assert_eq!(sql(&*st).search_docs_of_file(&f.id).unwrap(), 0);
}

#[tokio::test]
async fn the_backfill_sql_accepts_exactly_the_candidate_types() {
    use parla_server::extract::is_candidate;
    let srv = TestServer::start().await;
    let st = srv.storage();
    let office = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let odt = "application/vnd.oasis.opendocument.text";
    let mimes = [
        "text/plain",
        "text/csv",
        "text/markdown",
        "text/tab-separated-values",
        "text/x-unknown",
        "application/json",
        "application/x-ndjson",
        "application/pdf",
        "application/zip",
        "application/octet-stream",
        office,
        odt,
        "application/x-tar",
        "application/gzip",
        "image/png",
        "video/mp4",
        "audio/mpeg",
    ];
    let kinds = ["snippet", "pdf", "other", "image", "video", "audio", "file"];
    for m in mimes {
        for k in kinds {
            assert_eq!(
                sql(&*st).file_text_candidate_sql(m, k).unwrap(),
                is_candidate(m, k),
                "{m} as {k}"
            );
        }
    }
}

#[tokio::test]
async fn switching_content_search_off_updates_the_carrying_messages() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a
        .upload(
            "note.txt",
            "text/plain",
            b"a long enough note about tapirs".to_vec(),
        )
        .await;
    let posted: parla_protocol::Message = a
        .post_with_files(&general, "", &[&f.id])
        .await
        .expect(201)
        .typed();
    let st = srv.storage();
    until_holds("the text to be read", || {
        sql(&*st)
            .file_text_state(&f.id)
            .unwrap()
            .is_some_and(|s| s.0 == "indexed")
    })
    .await;
    assert!(a.file_meta(&f.id).await.expect(200).json()["excerpt"].is_string());
    let mut live = a.live().await;
    let _ = common::convs_people::quiet(&mut live).await;
    a.patch_settings(&serde_json::json!({ "file_content_search": false }))
        .await
        .expect(200);
    let evs = common::convs_people::events_of(&common::convs_people::quiet(&mut live).await);
    let updated: Vec<_> = evs
        .iter()
        .filter(|e| {
            matches!(&e.event, parla_protocol::Event::MessageUpdated { message } if message.ts == posted.ts)
        })
        .collect();
    assert_eq!(updated.len(), 1, "{evs:?}");
    // The message now carries the file without an excerpt.
    let hist = a.history(&general, "").await;
    let carried = serde_json::to_value(&hist.messages[0].files[0]).unwrap();
    assert!(carried.get("excerpt").is_none());
}

#[tokio::test]
async fn a_page_boundary_does_not_drop_the_second_file_of_one_message() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let (f1, f2, f3) = (
        a.upload("quokka-one.txt", "text/plain", b"x".to_vec())
            .await,
        a.upload("quokka-two.txt", "text/plain", b"x".to_vec())
            .await,
        a.upload("quokka-three.txt", "text/plain", b"x".to_vec())
            .await,
    );
    a.post_with_files(&general, "", &[&f1.id, &f2.id, &f3.id])
        .await
        .expect(201);
    // The text job rewrites each file's search body once it has read it, and
    // a relevance rank that changes between pages moves rows across the page
    // boundary. Wait for the index to settle before paging it.
    let st = srv.storage();
    until_holds_within_a_minute("the files' text to be indexed", || {
        [&f1, &f2, &f3].iter().all(|f| {
            sql(&*st)
                .file_text_state(&f.id)
                .unwrap()
                .is_some_and(|s| s.0 == "indexed")
        })
    })
    .await;
    for (sort, extra) in [("relevance", ""), ("newest", "")] {
        let mut seen: Vec<String> = vec![];
        let mut cursor: Option<String> = None;
        for _ in 0..10 {
            let mut q = format!("q=quokka&limit=1&sort={sort}{extra}");
            if let Some(c) = &cursor {
                q.push_str(&format!("&cursor={c}"));
            }
            let page = a.search_files(&q).await;
            seen.extend(page.items.iter().map(|h| h.file.id.clone()));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        seen.sort();
        let mut want = vec![f1.id.clone(), f2.id.clone(), f3.id.clone()];
        want.sort();
        assert_eq!(seen, want, "{sort}");
    }
    let _ = (T0, clock);
}

/// PostgreSQL only: the search triggers of a file lock its row, so a detach
/// and an attach of the same file in two transactions cannot interleave.
#[tokio::test]
async fn the_search_triggers_lock_the_files_row() {
    let srv = TestServer::start().await;
    let Some(db) = srv.pg_db() else {
        eprintln!("skipped: the suite does not run on PostgreSQL");
        return;
    };
    let cfg = db.cfg.clone();
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let f = a.upload("locked.txt", "text/plain", b"x".to_vec()).await;
    a.post_with_files(&general, "", &[&f.id]).await.expect(201);
    let (conv, file) = (general.clone(), f.id.clone());
    std::thread::scope(|sc| {
        sc.spawn(|| {
            let mut one = cfg.connect().unwrap();
            let mut two = cfg.connect().unwrap();
            let try_lock = |c: &mut postgres::Client| {
                let mut t = c.transaction().unwrap();
                let r = t.query("SELECT 1 FROM files WHERE id = $1 FOR UPDATE NOWAIT", &[&file]);
                let _ = t.rollback();
                r.err().and_then(|e| e.code().cloned())
            };
            // Nobody holds the row: the probe itself works.
            assert_eq!(try_lock(&mut two), None);
            // A detach of the last carrier holds it until it ends.
            let mut t = one.transaction().unwrap();
            t.execute("DELETE FROM message_files WHERE file = $1", &[&file])
                .unwrap();
            assert_eq!(
                try_lock(&mut two),
                Some(postgres::error::SqlState::LOCK_NOT_AVAILABLE),
                "detach"
            );
            // Put the carrier back, in a transaction of its own: an attach
            // holds the row too.
            t.commit().unwrap();
            let mut t = one.transaction().unwrap();
            t.execute(
                "INSERT INTO message_files (conversation, ts, file, position) VALUES ($1, 7, $2, 0)",
                &[&conv, &file],
            )
            .unwrap();
            assert_eq!(
                try_lock(&mut two),
                Some(postgres::error::SqlState::LOCK_NOT_AVAILABLE),
                "attach"
            );
            t.rollback().unwrap();
        });
    });
}
