//! Helpers for the files and search tests (additive to the shared client).
#![allow(dead_code)]

use parla_protocol::{File, FileHit, MessageHit, Page, UploadTicket};
use serde_json::json;

use super::http::{Client, Resp};

impl Client {
    pub async fn create_file_resp(
        &self,
        name: &str,
        mime: &str,
        size: usize,
        key: Option<&str>,
    ) -> Resp {
        let mut b = json!({"name": name, "mime": mime, "size": size});
        if let Some(k) = key {
            b["idempotency_key"] = json!(k);
        }
        self.post_json(&self.wpath("/files"), &b).await
    }

    /// PUTs the bytes to the ticket's URL (no bearer token: the URL is the capability).
    pub async fn put_bytes(&self, ticket: &UploadTicket, bytes: Vec<u8>) -> Resp {
        let mut r = self.http.put(&ticket.upload.url).body(bytes);
        for (k, v) in &ticket.upload.headers {
            r = r.header(k, v);
        }
        let resp = r.send().await.expect("upload");
        Resp {
            status: resp.status().as_u16(),
            headers: resp.headers().clone(),
            body: resp.bytes().await.unwrap().to_vec(),
        }
    }

    pub async fn complete_resp(&self, id: &str) -> Resp {
        self.post_json(&self.wpath(&format!("/files/{id}/complete")), &json!({}))
            .await
    }

    /// All three steps; returns the completed file.
    pub async fn upload(&self, name: &str, mime: &str, bytes: Vec<u8>) -> File {
        let t: UploadTicket = self
            .create_file_resp(name, mime, bytes.len(), None)
            .await
            .expect(201)
            .typed();
        self.put_bytes(&t, bytes).await.expect(204);
        self.complete_resp(&t.file.id).await.expect(200).typed()
    }

    pub async fn file_meta(&self, id: &str) -> Resp {
        self.get(&self.wpath(&format!("/files/{id}"))).await
    }

    pub async fn content_resp(&self, id: &str, query: &str, headers: &[(&str, &str)]) -> Resp {
        let mut r = self
            .http
            .get(self.url(&self.wpath(&format!("/files/{id}/content{query}"))))
            .bearer_auth(&self.token);
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let resp = r.send().await.expect("content");
        Resp {
            status: resp.status().as_u16(),
            headers: resp.headers().clone(),
            body: resp.bytes().await.unwrap().to_vec(),
        }
    }

    pub async fn delete_file(&self, id: &str) -> Resp {
        self.delete(&self.wpath(&format!("/files/{id}"))).await
    }

    pub async fn post_with_files(&self, conv: &str, text: &str, ids: &[&str]) -> Resp {
        self.post_resp(conv, &json!({"text": text, "files": ids}))
            .await
    }

    pub async fn search_resp(&self, what: &str, query: &str) -> Resp {
        self.get(&self.wpath(&format!("/search/{what}?{query}")))
            .await
    }

    pub async fn search_messages(&self, query: &str) -> Page<MessageHit> {
        self.search_resp("messages", query)
            .await
            .expect(200)
            .typed()
    }

    pub async fn search_files(&self, query: &str) -> Page<FileHit> {
        self.search_resp("files", query).await.expect(200).typed()
    }

    pub async fn hit_texts(&self, query: &str) -> Vec<String> {
        self.search_messages(query)
            .await
            .items
            .into_iter()
            .map(|h| h.message.text)
            .collect()
    }
}

/// A PNG of `w` by `h` pixels.
pub fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([(x % 255) as u8, (y % 255) as u8, 90])
    });
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// A JPEG carrying an EXIF orientation tag (6 turns it a quarter).
pub fn jpeg_with_orientation(w: u32, h: u32, orientation: u16) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, _| image::Rgb([(x % 255) as u8, 20, 200]));
    let mut out = std::io::Cursor::new(vec![]);
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = out.into_inner();
    let mut exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
    exif.extend_from_slice(&orientation.to_be_bytes());
    exif.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
    seg.extend_from_slice(&exif);
    let mut v = jpeg[..2].to_vec();
    v.extend_from_slice(&seg);
    v.extend_from_slice(&jpeg[2..]);
    v
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut v = (data.len() as u32).to_be_bytes().to_vec();
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    v.extend_from_slice(&body);
    v.extend_from_slice(&crc32(&body).to_be_bytes());
    v
}

/// A tiny PNG whose header declares `w` by `h` pixels: a decompression bomb.
pub fn bomb_png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = w.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    v.extend(chunk(b"IHDR", &ihdr));
    v.extend(chunk(
        b"IDAT",
        &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    ));
    v.extend(chunk(b"IEND", &[]));
    v
}
