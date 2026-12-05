//! P9.2 files.

use serde_json::{Value, json};

use super::messages::mpath;
use crate::ctx::{Ctx, R, WAIT, ts_of};
use crate::{Check, Fail, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.2-upload-flow",
        Must,
        Some("files"),
        1,
        "three-step upload yields an attachable file with sniffed type and size",
        upload_flow
    );
    chk!(
        v,
        "P9.2-image-dimensions",
        Must,
        Some("files"),
        1,
        "PNG width and height are read from the bytes",
        dimensions
    );
    chk!(
        v,
        "P9.2-size-rules",
        Must,
        Some("files"),
        1,
        "size 0 is 400, over file_bytes is 413, a short or long body is refused",
        size_rules
    );
    chk!(
        v,
        "P9.2-upload-link",
        Must,
        Some("files"),
        1,
        "an upload link is single use; the same idempotency_key gives the same file",
        upload_link
    );
    chk!(
        v,
        "P9.2-type-from-bytes",
        Must,
        Some("files"),
        1,
        "markup is stored as text/plain; kind follows the bytes",
        type_sniff
    );
    chk!(
        v,
        "P9.2-attach",
        Must,
        Some("files"),
        2,
        "a message carries the uploader's completed files; others' files are 400",
        attach
    );
    chk!(
        v,
        "P9.2-files-per-message",
        Must,
        Some("files"),
        1,
        "more than limits.files_per_message is 413",
        per_message
    );
    chk!(
        v,
        "P9.2-visibility",
        Must,
        Some("files"),
        3,
        "a file is visible to its uploader and to readers of a message carrying it",
        visibility
    );
    chk!(
        v,
        "P9.2-content-headers",
        Must,
        Some("files"),
        1,
        "downloads are attachments with nosniff, sandbox and private caching",
        headers
    );
    chk!(
        v,
        "P9.2-range-etag",
        Must,
        Some("files"),
        1,
        "Range gives 206 or 416; If-None-Match gives 304",
        range_etag
    );
    chk!(
        v,
        "P9.2-thumbnails",
        Must,
        Some("files"),
        1,
        "?w= returns a re-encoded smaller image; bad widths are 400",
        thumbs
    );
    chk!(
        v,
        "P9.2-delete",
        Must,
        Some("files"),
        2,
        "deleting leaves a tombstone, message_updated and file_deleted",
        delete
    );
    chk!(
        v,
        "P9.2-storage",
        Should,
        Some("files"),
        1,
        "GET /storage reports usage to administrators",
        storage
    );
    chk!(
        v,
        "P9.2-no-bearer-needed-on-upload-url",
        Must,
        Some("files"),
        1,
        "the upload URL works without the bearer token",
        upload_no_bearer
    );
    chk!(
        v,
        "P9.2-content-search",
        Should,
        Some("file_content_search"),
        1,
        "the text of an uploaded text file is found by file search, with a snippet",
        content_search
    );
    chk!(
        v,
        "P9.2-preview",
        Should,
        Some("file_content_search"),
        2,
        "the uploader attaches a re-encoded preview image; another person cannot",
        preview
    );
    chk!(
        v,
        "P9.2-file-title",
        Must,
        Some("file_titles"),
        1,
        "the uploader edits a file title; bad titles are 400",
        file_title
    );
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut body = ty.to_vec();
    body.extend(data);
    out.extend(&body);
    out.extend(crc32(&body).to_be_bytes());
}

/// A solid-colour RGB PNG of `w` by `h`, in stored deflate blocks.
pub fn png(w: u32, h: u32) -> Vec<u8> {
    let mut raw = Vec::with_capacity((h * (w * 3 + 1)) as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend([(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, 90]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(b) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(b);
    }
    z.extend(adler32(&raw).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = vec![];
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Creates a file record; returns the `{ file, upload }` answer.
pub async fn create(
    c: &Ctx,
    u: usize,
    name: &str,
    mime: &str,
    size: usize,
    key: &str,
) -> Result<R, Fail> {
    c.post(
        u,
        &c.w("/files"),
        json!({"name": name, "mime": mime, "size": size, "idempotency_key": key}),
    )
    .await
}

/// Sends bytes to an upload link.
pub async fn put_bytes(c: &Ctx, upload: &Value, bytes: Vec<u8>) -> Result<R, Fail> {
    let method = upload["method"].as_str().unwrap_or("PUT");
    let url = upload["url"].as_str().unwrap_or("");
    let mut r = c
        .http
        .request(
            reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?,
            url,
        )
        .body(bytes);
    for (k, v) in upload["headers"].as_object().into_iter().flatten() {
        if let Some(v) = v.as_str() {
            r = r.header(k.as_str(), v);
        }
    }
    let resp = r.send().await.map_err(|e| format!("upload: {e}"))?;
    Ok(R {
        status: resp.status().as_u16(),
        headers: resp.headers().clone(),
        body: resp.bytes().await.map_err(|e| e.to_string())?.to_vec(),
    })
}

/// The whole flow; returns the completed File object.
pub async fn upload(
    c: &Ctx,
    u: usize,
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> Result<Value, Fail> {
    let j = create(c, u, name, mime, bytes.len(), &c.uniq("up"))
        .await?
        .ok(201)?;
    let up = put_bytes(c, &j["upload"], bytes).await?;
    ensure!(
        up.status / 100 == 2,
        "upload answered {}: {}",
        up.status,
        up.text()
    );
    let id = j["file"]["id"].as_str().unwrap_or("");
    let done = c
        .post(u, &c.w(&format!("/files/{id}/complete")), json!({}))
        .await?;
    ensure!(
        done.status / 100 == 2,
        "complete answered {}: {}",
        done.status,
        done.text()
    );
    let f = done.json();
    Ok(if f["id"].is_string() {
        f
    } else {
        f["file"].clone()
    })
}

/// Downloads a file URL with the bearer token, following one redirect without it.
pub async fn fetch(c: &Ctx, u: usize, url: &str, hdrs: &[(&str, &str)]) -> Result<R, Fail> {
    let mut r = c.http.get(url).bearer_auth(&c.users[u].token);
    for (k, v) in hdrs {
        r = r.header(*k, *v);
    }
    let mut resp = tokio::time::timeout(WAIT, r.send())
        .await
        .map_err(|_| "download timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    if resp.status().is_redirection()
        && let Some(l) = resp.headers().get("location").and_then(|l| l.to_str().ok())
    {
        resp = c.http.get(l).send().await.map_err(|e| e.to_string())?;
    }
    Ok(R {
        status: resp.status().as_u16(),
        headers: resp.headers().clone(),
        body: resp.bytes().await.map_err(|e| e.to_string())?.to_vec(),
    })
}

async fn upload_flow(c: &Ctx) -> Res {
    let bytes = b"hello conformance\nsecond line\n".to_vec();
    let f = upload(c, 0, "notes.txt", "text/plain", bytes.clone()).await?;
    ensure!(
        f["name"] == "notes.txt" && f["size"] == bytes.len(),
        "file {f}"
    );
    ensure!(
        f["mime"] == "text/plain" && f["kind"] == "snippet",
        "type {} kind {}",
        f["mime"],
        f["kind"]
    );
    ensure!(
        f["uploader"] == c.uid(0) && f["created"].is_u64(),
        "uploader/created {f}"
    );
    ensure!(
        f["preview"]
            .as_str()
            .is_some_and(|p| p.starts_with("hello")),
        "preview {}",
        f["preview"]
    );
    let url = f["url"].as_str().unwrap_or("");
    ensure!(
        url.starts_with(&c.api),
        "file url `{url}` is not under api_url `{}`",
        c.api
    );
    let d = fetch(c, 0, url, &[]).await?;
    ensure!(
        d.status == 200 && d.body == bytes,
        "download {} {} bytes",
        d.status,
        d.body.len()
    );
    let anon = c.http.get(url).send().await.map_err(|e| e.to_string())?;
    ensure!(
        anon.status().as_u16() == 401,
        "an anonymous download answered {}",
        anon.status()
    );
    Ok(())
}

async fn dimensions(c: &Ctx) -> Res {
    let f = upload(c, 0, "pic.png", "image/png", png(40, 30)).await?;
    ensure!(f["kind"] == "image" && f["mime"] == "image/png", "type {f}");
    ensure!(
        f["width"] == 40 && f["height"] == 30,
        "dimensions {} x {}",
        f["width"],
        f["height"]
    );
    Ok(())
}

async fn size_rules(c: &Ctx) -> Res {
    create(c, 0, "z.bin", "application/octet-stream", 0, &c.uniq("z"))
        .await?
        .err(400, "invalid_request")?;
    let big = c.limit("file_bytes", 1 << 30) as usize + 1;
    create(
        c,
        0,
        "big.bin",
        "application/octet-stream",
        big,
        &c.uniq("big"),
    )
    .await?
    .err(413, "too_large")?;
    let j = create(
        c,
        0,
        "a.bin",
        "application/octet-stream",
        10,
        &c.uniq("short"),
    )
    .await?
    .ok(201)?;
    let r = put_bytes(c, &j["upload"], vec![1; 5]).await?;
    ensure!(r.status == 400, "a short body answered {}", r.status);
    let j = create(
        c,
        0,
        "b.bin",
        "application/octet-stream",
        10,
        &c.uniq("long"),
    )
    .await?
    .ok(201)?;
    let r = put_bytes(c, &j["upload"], vec![1; 50]).await?;
    ensure!(r.status == 413, "a long body answered {}", r.status);
    Ok(())
}

async fn upload_link(c: &Ctx) -> Res {
    let key = c.uniq("link");
    let a = create(c, 0, "l.bin", "application/octet-stream", 4, &key)
        .await?
        .ok(201)?;
    let r = put_bytes(c, &a["upload"], vec![1; 4]).await?;
    ensure!(r.status / 100 == 2, "first upload answered {}", r.status);
    let r = put_bytes(c, &a["upload"], vec![1; 4]).await?;
    ensure!(
        r.status / 100 == 4,
        "an upload link was used twice ({})",
        r.status
    );
    let b = create(c, 0, "l.bin", "application/octet-stream", 4, &key).await?;
    ensure!(
        b.status == 200 || b.status == 201,
        "retry answered {}",
        b.status
    );
    ensure!(
        b.json()["file"]["id"] == a["file"]["id"],
        "the same key made another file"
    );
    Ok(())
}

async fn type_sniff(c: &Ctx) -> Res {
    let f = upload(
        c,
        0,
        "page.html",
        "text/html",
        b"<script>alert(1)</script>".to_vec(),
    )
    .await?;
    ensure!(
        f["mime"] == "text/plain",
        "declared HTML stored as {}",
        f["mime"]
    );
    let f = upload(
        c,
        0,
        "liar.png",
        "image/png",
        b"plain words, not an image".to_vec(),
    )
    .await?;
    ensure!(
        f["mime"] != "image/png" && f["kind"] != "image",
        "text declared as a PNG is {} {}",
        f["mime"],
        f["kind"]
    );
    let f = upload(c, 0, "real.dat", "application/octet-stream", png(8, 8)).await?;
    ensure!(
        f["mime"] == "image/png" && f["kind"] == "image",
        "PNG bytes are {} {}",
        f["mime"],
        f["kind"]
    );
    Ok(())
}

async fn attach(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let f = upload(c, 0, "a.txt", "text/plain", b"attached".to_vec()).await?;
    let id = f["id"].as_str().unwrap_or("").to_owned();
    let m = c
        .post_body(0, &conv, json!({"files": [id]}))
        .await?
        .ok(201)?;
    ensure!(
        m["files"][0]["id"] == id.as_str() && m["files"][0]["name"] == "a.txt",
        "files {}",
        m["files"]
    );
    let theirs = upload(c, 1, "b.txt", "text/plain", b"other".to_vec()).await?;
    let r = c
        .post_body(0, &conv, json!({"text": "x", "files": [theirs["id"]]}))
        .await?;
    ensure!(
        r.status == 400,
        "attaching another user's file answered {}",
        r.status
    );
    let r = c
        .post_body(
            0,
            &conv,
            json!({"text": "x", "files": ["f_does_not_exist"]}),
        )
        .await?;
    ensure!(
        r.status == 400,
        "attaching an unknown file answered {}",
        r.status
    );
    let other = c.channel(0, "channel", &[]).await?;
    c.post_body(0, &other, json!({"files": [id]}))
        .await?
        .ok(201)?;
    Ok(())
}

async fn per_message(c: &Ctx) -> Res {
    let n = c.limit("files_per_message", 10) as usize;
    if n > 30 {
        skip!("files_per_message is {n}");
    }
    let conv = c.channel(0, "channel", &[]).await?;
    let mut ids = vec![];
    for i in 0..=n {
        ids.push(
            upload(
                c,
                0,
                &format!("f{i}.txt"),
                "text/plain",
                format!("{i}").into_bytes(),
            )
            .await?["id"]
                .clone(),
        );
    }
    let r = c.post_body(0, &conv, json!({"files": ids})).await?;
    r.err(413, "too_large")?;
    ids = vec![];
    let _ = ids.len();
    Ok(())
}

async fn visibility(c: &Ctx) -> Res {
    let private = c.channel(0, "private", &[1]).await?;
    let f = upload(c, 0, "secret.txt", "text/plain", b"secret".to_vec()).await?;
    let url = f["url"].as_str().unwrap_or("").to_owned();
    let r = fetch(c, 2, &url, &[]).await?;
    ensure!(
        r.status == 404,
        "a stranger fetched an unattached file: {}",
        r.status
    );
    let r = fetch(c, 1, &url, &[]).await?;
    ensure!(
        r.status == 404,
        "a non-uploader fetched an unattached file: {}",
        r.status
    );
    c.post_body(0, &private, json!({"files": [f["id"]]}))
        .await?
        .ok(201)?;
    let r = fetch(c, 1, &url, &[]).await?;
    ensure!(r.status == 200, "a reader of the message got {}", r.status);
    let r = fetch(c, 2, &url, &[]).await?;
    ensure!(
        r.status == 404,
        "a non-member of the conversation got {}",
        r.status
    );
    Ok(())
}

async fn headers(c: &Ctx) -> Res {
    let f = upload(c, 0, "h.txt", "text/plain", b"headers".to_vec()).await?;
    let r = fetch(c, 0, f["url"].as_str().unwrap_or(""), &[]).await?;
    ensure!(
        r.header("content-disposition")
            .is_some_and(|d| d.starts_with("attachment")),
        "content-disposition {:?}",
        r.header("content-disposition")
    );
    ensure!(
        r.header("x-content-type-options").as_deref() == Some("nosniff"),
        "nosniff missing"
    );
    ensure!(
        r.header("content-security-policy")
            .is_some_and(|d| d.contains("sandbox")),
        "CSP sandbox missing"
    );
    ensure!(
        r.header("cache-control")
            .is_some_and(|d| d.contains("private")),
        "Cache-Control private missing"
    );
    ensure!(
        r.header("etag").is_some_and(|e| !e.starts_with("W/")),
        "a strong ETag is missing"
    );
    let f = upload(
        c,
        0,
        "x.svg",
        "image/svg+xml",
        b"<svg xmlns='http://www.w3.org/2000/svg'><script>1</script></svg>".to_vec(),
    )
    .await?;
    let r = fetch(c, 0, f["url"].as_str().unwrap_or(""), &[]).await?;
    let ct = r.header("content-type").unwrap_or_default();
    ensure!(
        !ct.contains("svg") && !ct.contains("html"),
        "SVG served as {ct}"
    );
    Ok(())
}

async fn range_etag(c: &Ctx) -> Res {
    let data: Vec<u8> = (0..100u8).collect();
    let f = upload(c, 0, "r.bin", "application/octet-stream", data.clone()).await?;
    let url = f["url"].as_str().unwrap_or("").to_owned();
    let r = fetch(c, 0, &url, &[("range", "bytes=10-19")]).await?;
    ensure!(
        r.status == 206 && r.body == data[10..20],
        "range answered {} with {} bytes",
        r.status,
        r.body.len()
    );
    ensure!(
        r.header("content-range").as_deref() == Some("bytes 10-19/100"),
        "content-range {:?}",
        r.header("content-range")
    );
    let r = fetch(c, 0, &url, &[("range", "bytes=1000-")]).await?;
    ensure!(
        r.status == 416,
        "an unsatisfiable range answered {}",
        r.status
    );
    ensure!(
        r.header("content-range").as_deref() == Some("bytes */100"),
        "416 content-range {:?}",
        r.header("content-range")
    );
    let full = fetch(c, 0, &url, &[]).await?;
    let etag = full.header("etag").unwrap_or_default();
    let r = fetch(c, 0, &url, &[("if-none-match", &etag)]).await?;
    ensure!(r.status == 304, "If-None-Match answered {}", r.status);
    Ok(())
}

async fn thumbs(c: &Ctx) -> Res {
    let f = upload(c, 0, "big.png", "image/png", png(400, 300)).await?;
    ensure!(
        f["thumbs"]
            .as_array()
            .is_some_and(|t| t.iter().any(|x| x["width"] == 360 || x["width"] == 64)),
        "thumbs {}",
        f["thumbs"]
    );
    let url = f["url"].as_str().unwrap_or("").to_owned();
    let r = fetch(c, 0, &format!("{url}?w=64"), &[]).await?;
    ensure!(
        r.status == 200 && r.body.starts_with(&[0x89, b'P', b'N', b'G']),
        "thumbnail {} {}",
        r.status,
        r.header("content-type").unwrap_or_default()
    );
    ensure!(
        r.body.len() < png(400, 300).len(),
        "thumbnail is not smaller"
    );
    let r = fetch(c, 0, &format!("{url}?w=1280"), &[]).await?;
    ensure!(r.status == 200, "w=1280 answered {}", r.status);
    let r = fetch(c, 0, &format!("{url}?w=100"), &[]).await?;
    ensure!(r.status == 400, "w=100 answered {}", r.status);
    let t = upload(c, 0, "t.txt", "text/plain", b"text".to_vec()).await?;
    let r = fetch(
        c,
        0,
        &format!("{}?w=64", t["url"].as_str().unwrap_or("")),
        &[],
    )
    .await?;
    ensure!(r.status == 422, "a thumbnail of text answered {}", r.status);
    Ok(())
}

async fn delete(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let f = upload(c, 0, "gone.txt", "text/plain", b"bye".to_vec()).await?;
    let id = f["id"].as_str().unwrap_or("").to_owned();
    let m = c
        .post_body(0, &conv, json!({"text": "with file", "files": [id]}))
        .await?
        .ok(201)?;
    let r = c.delete(1, &c.w(&format!("/files/{id}"))).await?;
    ensure!(
        r.status == 403 || r.status == 404,
        "another user's delete answered {}",
        r.status
    );
    let mut s = c.live(1).await?;
    let r = c.delete(0, &c.w(&format!("/files/{id}"))).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    // The server may also announce an excerpt it has just read out of the
    // file (§9.2.2) before the deletion: wait for the tombstone.
    let e = s
        .wait_ty("message_updated", |f| {
            f["message"]["ts"] == m["ts"] && f["message"]["files"][0]["deleted"] == true
        })
        .await?;
    ensure!(
        e["message"]["files"][0]["deleted"] == true,
        "tombstone {}",
        e["message"]["files"]
    );
    s.wait_ty("file_deleted", |f| f["file"] == id.as_str())
        .await?;
    let g = c.get(1, &mpath(c, &conv, ts_of(&m))).await?.ok(200)?;
    ensure!(
        g["files"][0]["deleted"] == true && g["text"] == "with file",
        "message {g}"
    );
    let r = fetch(c, 0, f["url"].as_str().unwrap_or(""), &[]).await?;
    ensure!(
        r.status == 410 || r.status == 404,
        "a deleted file answered {}",
        r.status
    );
    Ok(())
}

async fn storage(c: &Ctx) -> Res {
    let r = c.get(0, &c.w("/storage")).await?;
    if r.status == 403 {
        skip!("user 0 is not an administrator");
    }
    let j = r.ok(200)?;
    ensure!(
        j["bytes_used"].is_u64() && j["file_count"].is_u64(),
        "storage {j}"
    );
    Ok(())
}

async fn upload_no_bearer(c: &Ctx) -> Res {
    let j = create(c, 0, "nb.bin", "application/octet-stream", 3, &c.uniq("nb"))
        .await?
        .ok(201)?;
    let up = &j["upload"];
    ensure!(
        up["url"].as_str().is_some_and(|u| u.starts_with("http")),
        "upload.url is not absolute"
    );
    let r = put_bytes(c, up, vec![1, 2, 3]).await?;
    ensure!(
        r.status / 100 == 2,
        "upload without a bearer token answered {}",
        r.status
    );
    Ok(())
}

/// File search for `q`, until a hit shows or the wait is over (the text is
/// read by a job after the upload).
async fn search_until(c: &Ctx, q: &str) -> Result<Value, Fail> {
    let start = std::time::Instant::now();
    loop {
        let j = c
            .get(0, &c.w(&format!("/search/files?q={q}")))
            .await?
            .ok(200)?;
        if j["items"].as_array().is_some_and(|a| !a.is_empty()) || start.elapsed() > WAIT {
            return Ok(j);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

async fn content_search(c: &Ctx) -> Res {
    let word = c.uniq("quokka").replace('-', "");
    let conv = c.channel(0, "channel", &[]).await?;
    let f = upload(
        c,
        0,
        "field-notes.txt",
        "text/plain",
        format!("survey of the {word} habitat").into_bytes(),
    )
    .await?;
    c.post_body(0, &conv, json!({"text": "notes", "files": [f["id"]]}))
        .await?
        .ok(201)?;
    let j = search_until(c, &word).await?;
    let it = &j["items"][0];
    ensure!(it["file"]["id"] == f["id"], "content hit {j}");
    ensure!(
        it["snippet"].as_str().is_some_and(|s| s.contains('\u{2}')),
        "the hit has no marked snippet: {j}"
    );
    Ok(())
}

async fn preview(c: &Ctx) -> Res {
    let f = upload(c, 0, "doc.pdf", "application/pdf", b"%PDF-1.4 x".to_vec()).await?;
    let id = f["id"].as_str().unwrap_or("").to_owned();
    let path = c.w(&format!("/files/{id}/preview"));
    let src = png(40, 30);
    let r = c.send_raw(Some(1), "PUT", &path, Some(src.clone())).await?;
    ensure!(
        r.status == 403 || r.status == 404,
        "another person's PUT answered {}",
        r.status
    );
    let r = c.send_raw(Some(0), "PUT", &path, Some(src)).await?;
    ensure!(r.status == 200, "PUT preview answered {}", r.status);
    ensure!(
        r.json()["preview_image"]["width"]
            .as_u64()
            .is_some_and(|w| w > 0),
        "the file object has no preview_image: {}",
        r.text()
    );
    let g = c.send_raw(Some(0), "GET", &path, None).await?;
    ensure!(
        g.status == 200 && g.body.starts_with(&[0x89, b'P', b'N', b'G']),
        "GET preview answered {}",
        g.status
    );
    let r = c
        .send_raw(Some(0), "PUT", &path, Some(b"not an image".to_vec()))
        .await?;
    ensure!(r.status == 400, "text as a preview answered {}", r.status);
    Ok(())
}

async fn file_title(c: &Ctx) -> Res {
    let f = upload(c, 0, "t.png", "image/png", png(8, 8)).await?;
    let id = f["id"].as_str().unwrap_or("").to_owned();
    let path = c.w(&format!("/files/{id}"));
    let title = c.uniq("title");
    let r = c.patch(0, &path, json!({"title": title})).await?.ok(200)?;
    ensure!(r["title"] == title.as_str(), "{r}");
    let r = c.patch(0, &path, json!({"title": ""})).await?;
    ensure!(r.status == 400, "empty title answered {}", r.status);
    let r = c.patch(0, &path, json!({"title": null})).await?.ok(200)?;
    ensure!(r.get("title").is_none(), "title not cleared: {r}");
    Ok(())
}
