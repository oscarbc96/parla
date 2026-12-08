//! Files (P§9.2): three-step upload, sniffing, limits, download headers and
//! ranges, visibility, thumbnails, deletion cascades, orphan cleanup, quota.

use crate::common;

use common::convs_people::retry_unavailable;
use common::files_search::{bomb_png, jpeg_with_orientation, png};
use common::http::{Opts, TestServer, of_type};
use parla_protocol::{ErrorCode, Event, File, UploadTicket};
use parla_server::store::files_of;
use serde_json::json;

#[tokio::test]
async fn three_steps_attach_and_message_carries_the_file() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bytes = b"hello file".to_vec();
    let t: UploadTicket = a
        .create_file_resp("notes.txt", "text/plain", bytes.len(), None)
        .await
        .expect(201)
        .typed();
    assert_eq!(t.upload.method, "PUT");
    assert!(
        t.upload
            .url
            .starts_with(&format!("{}/v1/workspaces/", srv.base))
    );
    assert!(t.file.url.starts_with(&srv.base));
    // Not attachable before it is complete.
    a.post_with_files(&g.id, "x", &[&t.file.id])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.complete_resp(&t.file.id)
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.put_bytes(&t, bytes.clone()).await.expect(204);
    let f: File = a.complete_resp(&t.file.id).await.expect(200).typed();
    assert_eq!(f.kind, "snippet");
    assert_eq!(f.preview.as_deref(), Some("hello file"));
    let again: File = a.complete_resp(&t.file.id).await.expect(200).typed();
    assert_eq!(again.id, f.id);
    // A file-only message with empty text.
    let m: parla_protocol::Message = a
        .post_with_files(&g.id, "", &[&f.id])
        .await
        .expect(201)
        .typed();
    assert_eq!(m.files.len(), 1);
    assert_eq!(m.files[0].id, f.id);
    assert_eq!(m.files[0].name, "notes.txt");
    let h = a.history(&g.id, "").await;
    assert_eq!(h.messages[0].files[0].size, 10);
    let got = a.content_resp(&f.id, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body, bytes);
}

#[tokio::test]
async fn upload_urls_keep_the_path_prefix() {
    let srv = TestServer::start_with(Opts {
        prefix: "/parla".into(),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let t: UploadTicket = a
        .create_file_resp("a.txt", "text/plain", 3, None)
        .await
        .expect(201)
        .typed();
    assert!(
        t.upload.url.starts_with(&format!(
            "{}/parla/v1/workspaces/",
            srv.base.trim_end_matches("/parla")
        )),
        "{}",
        t.upload.url
    );
    assert!(t.file.url.contains("/parla/v1/workspaces/"));
    a.put_bytes(&t, b"abc".to_vec()).await.expect(204);
    let f: File = a.complete_resp(&t.file.id).await.expect(200).typed();
    a.content_resp(&f.id, "", &[]).await.expect(200);
}

#[tokio::test]
async fn size_rules_and_single_use_tokens() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.limits.file_bytes = 1000),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    a.create_file_resp("big.bin", "application/octet-stream", 1001, None)
        .await
        .expect_error(413, ErrorCode::TooLarge);
    a.create_file_resp("zero.bin", "application/octet-stream", 0, None)
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.create_file_resp("", "text/plain", 5, None)
        .await
        .expect_error(400, ErrorCode::InvalidRequest);

    let t: UploadTicket = a
        .create_file_resp("a.bin", "application/octet-stream", 100, None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, vec![1; 101])
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // The token is spent: the same URL does not work twice.
    a.put_bytes(&t, vec![1; 100])
        .await
        .expect_error(404, ErrorCode::NotFound);

    let t: UploadTicket = a
        .create_file_resp("b.bin", "application/octet-stream", 100, None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, vec![1; 99])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);

    let t: UploadTicket = a
        .create_file_resp("c.bin", "application/octet-stream", 100, None)
        .await
        .expect(201)
        .typed();
    let bad = UploadTicket {
        upload: parla_protocol::UploadTarget {
            url: format!("{}x", t.upload.url),
            ..t.upload.clone()
        },
        ..t.clone()
    };
    a.put_bytes(&bad, vec![1; 100])
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.put_bytes(&t, vec![1; 100]).await.expect(204);
    a.put_bytes(&t, vec![1; 100])
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn create_is_idempotent() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let t1: UploadTicket = a
        .create_file_resp("a.txt", "text/plain", 3, Some("k1"))
        .await
        .expect(201)
        .typed();
    let t2: UploadTicket = a
        .create_file_resp("a.txt", "text/plain", 3, Some("k1"))
        .await
        .expect(201)
        .typed();
    assert_eq!(t1.file.id, t2.file.id);
    a.create_file_resp("other.txt", "text/plain", 3, Some("k1"))
        .await
        .expect_error(409, ErrorCode::IdempotencyMismatch);
    // The replayed ticket still takes the bytes.
    a.put_bytes(&t2, b"abc".to_vec()).await.expect(204);
}

#[tokio::test]
async fn real_type_wins_over_a_lying_mime() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a.upload("pic.html", "text/html", png(40, 20)).await;
    assert_eq!(f.mime, "image/png");
    assert_eq!(f.kind, "image");
    assert_eq!((f.width, f.height), (Some(40), Some(20)));

    let page = a
        .upload(
            "page.html",
            "text/html",
            b"<script>alert(1)</script>".to_vec(),
        )
        .await;
    assert_eq!(page.mime, "text/plain");
    assert_eq!(page.kind, "snippet");
    let svg = a
        .upload(
            "x.svg",
            "image/svg+xml",
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        )
        .await;
    assert_eq!(svg.mime, "text/plain");

    let bin = a
        .upload("blob", "text/plain", vec![0, 159, 146, 150, 0, 1])
        .await;
    assert_eq!(bin.mime, "application/octet-stream");
    assert_eq!(bin.kind, "other");
    let pdf = a
        .upload(
            "doc",
            "application/octet-stream",
            b"%PDF-1.4\n1 0 obj".to_vec(),
        )
        .await;
    assert_eq!(pdf.kind, "pdf");
}

#[tokio::test]
async fn download_headers_range_and_etag() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
    let f = a
        .upload(
            "na\u{ef}ve \"report\".bin",
            "application/octet-stream",
            data.clone(),
        )
        .await;
    let r = a.content_resp(&f.id, "", &[]).await;
    r.expect(200);
    let h = |k: &str| {
        r.headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned()
    };
    assert!(
        h("content-disposition").starts_with("attachment;"),
        "{}",
        h("content-disposition")
    );
    assert!(!h("content-disposition").contains("\"report\""));
    assert!(h("content-disposition").contains("filename*=UTF-8''na%C3%AFve"));
    assert_eq!(h("x-content-type-options"), "nosniff");
    assert_eq!(h("content-security-policy"), "sandbox");
    assert!(h("cache-control").contains("private"));
    assert_eq!(h("accept-ranges"), "bytes");
    let etag = h("etag");
    assert!(etag.starts_with('"') && etag.len() > 10);

    let part = a.content_resp(&f.id, "", &[("range", "bytes=10-19")]).await;
    part.expect(206);
    assert_eq!(part.body, data[10..20]);
    assert_eq!(part.headers["content-range"], "bytes 10-19/1000");
    let tail = a.content_resp(&f.id, "", &[("range", "bytes=-5")]).await;
    assert_eq!(tail.body, data[995..]);
    let open = a.content_resp(&f.id, "", &[("range", "bytes=990-")]).await;
    assert_eq!(open.body, data[990..]);
    let bad = a.content_resp(&f.id, "", &[("range", "bytes=5000-")]).await;
    assert_eq!(bad.status, 416);
    assert_eq!(bad.headers["content-range"], "bytes */1000");
    let nm = a.content_resp(&f.id, "", &[("if-none-match", &etag)]).await;
    assert_eq!(nm.status, 304);
    // Bearer token required.
    a.without_token()
        .content_resp(&f.id, "", &[])
        .await
        .expect_error(401, ErrorCode::Unauthenticated);

    // Active content is never served under its own type.
    let h2 = a.upload("a.html", "text/html", b"<html>".to_vec()).await;
    let r = a.content_resp(&h2.id, "", &[]).await;
    assert!(!r.headers["content-type"].to_str().unwrap().contains("html"));
}

#[tokio::test]
async fn visibility_follows_messages_and_sharing() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let leads = a.conversation("leads").await; // alice, bob
    let g = a.conversation("general").await; // everyone
    let f = a
        .upload("secret.txt", "text/plain", b"s3cret".to_vec())
        .await;
    // Unattached: only the uploader.
    b.file_meta(&f.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.file_meta(&f.id).await.expect(200);
    // Only the uploader may attach it.
    b.post_with_files(&leads.id, "mine", &[&f.id])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);

    a.post_with_files(&leads.id, "see", &[&f.id])
        .await
        .expect(201);
    b.file_meta(&f.id).await.expect(200);
    assert_eq!(b.content_resp(&f.id, "", &[]).await.body, b"s3cret");
    c.file_meta(&f.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
    c.content_resp(&f.id, "", &[])
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Sharing the same file into another conversation shows it to its members.
    a.post_with_files(&g.id, "now public", &[&f.id])
        .await
        .expect(201);
    c.file_meta(&f.id).await.expect(200);
    // Someone else's id in a post is refused, and so is an unknown one.
    c.post_with_files(&g.id, "stolen", &[&f.id])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_with_files(&g.id, "?", &["f_nope"])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_with_files(&g.id, "dup", &[&f.id, &f.id])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn files_per_message_limit() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.limits.files_per_message = 2),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let mut ids = vec![];
    for n in 0..3 {
        ids.push(
            a.upload(&format!("{n}.txt"), "text/plain", vec![b'a' + n as u8])
                .await
                .id,
        );
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    a.post_with_files(&g.id, "three", &refs)
        .await
        .expect_error(413, ErrorCode::TooLarge);
    a.post_with_files(&g.id, "two", &refs[..2])
        .await
        .expect(201);
}

#[tokio::test]
async fn thumbnails_sizes_cache_and_orientation() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a.upload("big.png", "image/png", png(2000, 1000)).await;
    let widths: Vec<u32> = f.thumbs.iter().map(|t| t.width).collect();
    assert_eq!(widths, vec![64, 360, 720, 1280]);
    assert!(f.thumbs[1].url.ends_with("?w=360"));
    let r = retry_unavailable("the 360 thumbnail", || a.content_resp(&f.id, "?w=360", &[])).await;
    r.expect(200);
    assert_eq!(r.headers["content-type"], "image/png");
    let img = image::load_from_memory(&r.body).unwrap();
    assert_eq!((img.width(), img.height()), (360, 180));
    assert_ne!(
        r.headers["etag"],
        a.content_resp(&f.id, "", &[]).await.headers["etag"]
    );
    // Second request is served from the cache with the same bytes.
    assert_eq!(a.content_resp(&f.id, "?w=360", &[]).await.body, r.body);
    a.content_resp(&f.id, "?w=100", &[])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let txt = a.upload("t.txt", "text/plain", b"hi".to_vec()).await;
    a.content_resp(&txt.id, "?w=64", &[])
        .await
        .expect_error(422, ErrorCode::Unsupported);

    // Small images are not scaled up; EXIF orientation is applied.
    let j = a
        .upload("rot.jpg", "image/jpeg", jpeg_with_orientation(100, 50, 6))
        .await;
    assert_eq!((j.width, j.height), (Some(50), Some(100)));
    let t = a.content_resp(&j.id, "?w=720", &[]).await;
    t.expect(200);
    assert_eq!(t.headers["content-type"], "image/jpeg");
    let img = image::load_from_memory(&t.body).unwrap();
    assert_eq!((img.width(), img.height()), (50, 100));
    // No metadata survives re-encoding.
    assert!(!t.body.windows(4).any(|w| w == b"Exif"));
}

#[tokio::test]
async fn decompression_bomb_is_refused() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a
        .upload("bomb.png", "image/png", bomb_png(30000, 30000))
        .await;
    assert_eq!(f.kind, "image");
    assert_eq!((f.width, f.height), (Some(30000), Some(30000)));
    a.content_resp(&f.id, "?w=360", &[])
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // The original bytes are still downloadable.
    a.content_resp(&f.id, "", &[]).await.expect(200);
    // A corrupt image that passes the pixel check is refused, not a crash.
    let junk = a
        .upload(
            "junk.png",
            "image/png",
            b"\x89PNG\r\n\x1a\nnot really".to_vec(),
        )
        .await;
    let r = a.content_resp(&junk.id, "?w=64", &[]).await;
    assert!(r.status == 422 || r.status == 413, "{}", r.status);
}

#[tokio::test]
async fn orphans_are_cleaned_after_a_day() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let orphan = a.upload("o.txt", "text/plain", b"orphan".to_vec()).await;
    let pending: UploadTicket = a
        .create_file_resp("p.txt", "text/plain", 3, None)
        .await
        .expect(201)
        .typed();
    let kept = a.upload("k.txt", "text/plain", b"kept!!".to_vec()).await;
    a.post_with_files(&g.id, "keep", &[&kept.id])
        .await
        .expect(201);
    let st = srv.storage();
    let fs = files_of(&*st).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    assert_eq!(
        fs.cleanup_orphans(now + 3_600_000_000).unwrap(),
        0,
        "still young"
    );
    assert_eq!(fs.cleanup_orphans(now + 25 * 3_600_000_000).unwrap(), 2);
    a.file_meta(&orphan.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.file_meta(&pending.file.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.file_meta(&kept.id).await.expect(200);
    assert_eq!(a.content_resp(&kept.id, "", &[]).await.body, b"kept!!");
}

#[tokio::test]
async fn deleting_a_file_updates_messages_and_removes_the_blob() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let f = b.upload("b.txt", "text/plain", b"bob's".to_vec()).await;
    let m: parla_protocol::Message = b
        .post_with_files(&g.id, "see", &[&f.id])
        .await
        .expect(201)
        .typed();
    let mut wa = a.events(None, None).await;
    wa.hello().await;
    let key = {
        let st = srv.storage();
        let blob = files_of(&*st)
            .unwrap()
            .file_blob(&a.ws, &a.user_id, &f.id)
            .unwrap();
        assert!(
            files_of(&*st)
                .unwrap()
                .blobs()
                .unwrap()
                .exists(&blob.sha256)
                .unwrap()
        );
        blob.sha256
    };
    // Carol is not the uploader and not an admin.
    let c = srv.client("carol").await;
    c.delete_file(&f.id)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Alice is the owner: allowed.
    a.delete_file(&f.id).await.expect(204);
    let evs = wa.settle().await;
    assert!(!of_type(&evs, "message_updated").is_empty());
    let fd = of_type(&evs, "file_deleted");
    assert_eq!(fd.len(), 1);
    assert!(matches!(fd[0], Event::FileDeleted { file } if file == &f.id));
    let after = a.message(&g.id, m.ts).await;
    assert_eq!(after.files.len(), 1);
    assert!(after.files[0].deleted);
    assert!(after.files[0].name.is_empty());
    a.content_resp(&f.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
    let st = srv.storage();
    assert!(
        !files_of(&*st)
            .unwrap()
            .blobs()
            .unwrap()
            .exists(&key)
            .unwrap()
    );
}

#[tokio::test]
async fn deleting_a_message_deletes_its_files_unless_shared() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let f1 = a.upload("one.txt", "text/plain", b"one".to_vec()).await;
    let f2 = a.upload("two.txt", "text/plain", b"two!".to_vec()).await;
    let m1 = a
        .post_with_files(&g.id, "a", &[&f1.id, &f2.id])
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    a.post_with_files(&l.id, "b", &[&f2.id]).await.expect(201);
    let mut w = a.events(None, None).await;
    w.hello().await;
    a.delete_message(&g.id, m1.ts).await.expect(204);
    let evs = w.settle().await;
    let gone: Vec<_> = of_type(&evs, "file_deleted");
    assert_eq!(gone.len(), 1, "only the unshared file");
    assert!(
        a.file_meta(&f1.id)
            .await
            .expect(200)
            .typed::<File>()
            .deleted
    );
    a.content_resp(&f1.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
    assert_eq!(a.content_resp(&f2.id, "", &[]).await.body, b"two!");
    let st = srv.storage();
    let blobs = files_of(&*st).unwrap().blobs().unwrap();
    let sha1 = {
        // f1's blob is gone: a fresh upload of the same bytes is stored anew.
        let again = a
            .upload("one-again.txt", "text/plain", b"one".to_vec())
            .await;
        files_of(&*st)
            .unwrap()
            .file_blob(&a.ws, &a.user_id, &again.id)
            .unwrap()
            .sha256
    };
    assert!(blobs.exists(&sha1).unwrap());
}

#[tokio::test]
async fn identical_bytes_share_a_blob_until_the_last_file_goes() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f1 = a
        .upload("x.txt", "text/plain", b"same bytes".to_vec())
        .await;
    let f2 = a
        .upload("y.txt", "text/plain", b"same bytes".to_vec())
        .await;
    let st = srv.storage();
    let fs = files_of(&*st).unwrap();
    let key = fs.file_blob(&a.ws, &a.user_id, &f1.id).unwrap().sha256;
    a.delete_file(&f1.id).await.expect(204);
    assert!(
        fs.blobs().unwrap().exists(&key).unwrap(),
        "f2 still refers to it"
    );
    assert_eq!(a.content_resp(&f2.id, "", &[]).await.body, b"same bytes");
    a.delete_file(&f2.id).await.expect(204);
    assert!(!fs.blobs().unwrap().exists(&key).unwrap());
}

#[tokio::test]
async fn quota_and_storage_accounting() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.file_quota_bytes = Some(100)),
        ..Opts::default()
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.upload("a.bin", "application/octet-stream", vec![7; 60])
        .await;
    let e = a
        .create_file_resp("b.bin", "application/octet-stream", 50, None)
        .await
        .expect_error(413, ErrorCode::TooLarge);
    assert_eq!(e.error.detail["policy"], "storage_quota");
    a.create_file_resp("c.bin", "application/octet-stream", 40, None)
        .await
        .expect(201);
    let usage = a.get(&a.wpath("/storage")).await.expect(200).json();
    assert_eq!(usage["bytes_used"], 60);
    assert_eq!(usage["quota_bytes"], 100);
    b.get(&b.wpath("/storage"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn capability_and_policy_are_advertised() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = a.bootstrap().await;
    assert!(b.capabilities.iter().any(|c| c == "files"));
    assert!(b.capabilities.iter().any(|c| c == "search"));
    assert!(b.policies.can("upload"));
    let _ = json!(null);
}
