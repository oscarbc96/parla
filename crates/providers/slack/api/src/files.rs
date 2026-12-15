//! File info, external upload and downloads that only talk to file hosts.
//!
//! The upload flow follows the public docs (`files.getUploadURLExternal`, POST the
//! bytes, `files.completeUploadExternal`). Recorded clips use the web client's own
//! flow (`files.getUploadURL`, multipart POST, `files.completeUpload`, `files.share`,
//! captured 2026-12-15, see docs/providers/slack/web-client/files.md "Clips").

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, USER_AGENT};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;
use url::Url;

use crate::client::{Retry, transport};
use crate::types::File;
use crate::{ApiError, Priority, WebClient, method};

/// What an upload sends: a file read when the upload runs, or bytes already held.
#[derive(Clone, Copy, Debug)]
pub enum UploadContent<'a> {
    Path(&'a Path),
    Bytes(&'a Arc<[u8]>),
}

const MAX_REDIRECTS: usize = 3;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(900);

/// True for `https` URLs on a Slack file host: `files.slack.com`,
/// `slack-files.com`, a subdomain of `slack-edge.com` or of `slack.com`.
pub fn is_file_host(url: &Url) -> bool {
    if url.scheme() != "https" || !matches!(url.port(), None | Some(443)) {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    host == "files.slack.com"
        || host == "slack-files.com"
        || host.ends_with(".slack-files.com")
        || host.ends_with(".slack-edge.com")
        || host.ends_with(".slack.com")
}

/// The hosts allowed to receive file requests. The default is the production list.
#[derive(Debug, Clone, Default)]
pub struct FileHosts {
    /// `host:port` authorities admitted over plain http (tests only).
    #[cfg(feature = "test-support")]
    extra: Vec<String>,
}

impl FileHosts {
    /// Admits a mock server's `host:port` (any scheme). Test-only.
    #[cfg(feature = "test-support")]
    pub fn with_test_authority(mut self, authority: &str) -> Self {
        self.extra.push(authority.to_string());
        self
    }

    pub fn allows(&self, url: &Url) -> bool {
        #[cfg(feature = "test-support")]
        if !is_file_host(url) {
            return match (url.host_str(), url.port_or_known_default()) {
                (Some(h), Some(p)) => self.extra.iter().any(|a| *a == format!("{h}:{p}")),
                _ => false,
            };
        }
        is_file_host(url)
    }
}

fn authority(url: &Url) -> (Option<String>, Option<u16>) {
    (
        url.host_str().map(str::to_ascii_lowercase),
        url.port_or_known_default(),
    )
}

#[derive(Deserialize)]
struct InfoResponse {
    file: File,
}

#[derive(Deserialize)]
struct UploadUrl {
    upload_url: String,
    file_id: String,
}

/// One file of [`WebClient::upload_clips`].
#[derive(Clone, Copy, Debug)]
pub struct ClipFile<'a> {
    pub content: UploadContent<'a>,
    pub name: &'a str,
    pub mime: &'a str,
    /// `slack_video` or `slack_audio` for a recorded clip, `None` for a plain file.
    pub subtype: Option<&'a str>,
}

/// What [`WebClient::upload_clips`] shared: the message and the files in it.
#[derive(Clone, Debug)]
pub struct SharedClips {
    /// The ts of the share message (`file_msg_ts`).
    pub ts: String,
    pub file_ids: Vec<String>,
}

#[derive(Deserialize)]
struct ClipUploadUrl {
    upload_url: String,
    file: String,
}

#[derive(Deserialize)]
struct FileShared {
    file_msg_ts: String,
}

#[derive(Deserialize)]
struct Completed {
    #[serde(default)]
    files: Vec<File>,
}

impl WebClient {
    pub async fn files_info(&self, file: &str) -> Result<File, ApiError> {
        let r: InfoResponse = self
            .call(method::FILES_INFO, &[("file", file)], Priority::Visible)
            .await?;
        Ok(r.file)
    }

    /// `files.delete`: deletes an uploaded file. `file_not_found` counts as
    /// success, as for a message: the goal "file gone" holds either way, and a
    /// retry after a lost reply sees exactly that error for a delete that worked.
    pub async fn files_delete(&self, file: &str) -> Result<(), ApiError> {
        let r = self
            .call_ok(
                method::FILES_DELETE,
                &[("file", file)],
                Priority::User,
                Retry::Idempotent,
            )
            .await;
        match r {
            Err(ApiError::Slack { error, .. })
                if error == "file_not_found" || error == "file_deleted" =>
            {
                Ok(())
            }
            other => other,
        }
    }

    /// GET with credentials, only on file hosts. Redirects are followed by hand
    /// (at most 3); each hop must be a file host and credentials are dropped on a
    /// hop to a different host.
    async fn get_file(&self, url: &str) -> Result<reqwest::Response, ApiError> {
        let mut url = Url::parse(url).map_err(|_| ApiError::ForeignHost)?;
        if !self.cfg.file_hosts.allows(&url) {
            return Err(ApiError::ForeignHost);
        }
        let origin = authority(&url);
        let mut creds = true;
        for _ in 0..=MAX_REDIRECTS {
            let mut req = self
                .http
                .get(url.clone())
                .timeout(DOWNLOAD_TIMEOUT)
                .header(USER_AGENT, &self.cfg.user_agent);
            if creds {
                req = req
                    .header(COOKIE, self.cookie.header_value())
                    .header(AUTHORIZATION, format!("Bearer {}", self.token.expose()))
                    .header(ORIGIN, "https://app.slack.com");
            }
            let resp = req.send().await.map_err(transport)?;
            let status = resp.status();
            if status.is_redirection() {
                let next = resp
                    .headers()
                    .get(LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|l| url.join(l).ok())
                    .ok_or(ApiError::Http {
                        status: status.as_u16(),
                    })?;
                if !self.cfg.file_hosts.allows(&next) {
                    return Err(ApiError::ForeignHost);
                }
                if authority(&next) != origin {
                    creds = false;
                }
                url = next;
                continue;
            }
            if !status.is_success() {
                return Err(ApiError::Http {
                    status: status.as_u16(),
                });
            }
            return Ok(resp);
        }
        Err(ApiError::Transport("too many redirects".to_string()))
    }

    /// Whole body in memory, at most `max_bytes`.
    pub async fn fetch_private(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, ApiError> {
        let mut resp = self.get_file(url).await?;
        if resp.content_length().is_some_and(|n| n > max_bytes) {
            return Err(ApiError::TooLarge { max: max_bytes });
        }
        let mut out = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(transport)? {
            if out.len() as u64 + chunk.len() as u64 > max_bytes {
                return Err(ApiError::TooLarge { max: max_bytes });
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Streams to `<dest>.part` and renames on success; returns the byte count.
    pub async fn download_to(&self, url: &str, dest: &Path) -> Result<u64, ApiError> {
        let mut resp = self.get_file(url).await?;
        let mut part = dest.as_os_str().to_owned();
        part.push(".part");
        let part = std::path::PathBuf::from(part);
        let io = |e: std::io::Error| ApiError::Io(e.kind().to_string());
        let result = async {
            let mut f = tokio::fs::File::create(&part).await.map_err(io)?;
            let mut n = 0u64;
            while let Some(chunk) = resp.chunk().await.map_err(transport)? {
                f.write_all(&chunk).await.map_err(io)?;
                n += chunk.len() as u64;
            }
            f.flush().await.map_err(io)?;
            drop(f);
            tokio::fs::rename(&part, dest).await.map_err(io)?;
            Ok(n)
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    /// `files.getUploadURLExternal` per file, POST the bytes, then one
    /// `files.completeUploadExternal` that shares them all in one message.
    pub async fn upload_files(
        &self,
        channel: &str,
        thread_ts: Option<&str>,
        files: &[(&Path, &str, Option<&str>)],
        initial_comment: Option<&str>,
    ) -> Result<Vec<File>, ApiError> {
        let files: Vec<_> = files
            .iter()
            .map(|(p, n, t)| (UploadContent::Path(p), *n, *t))
            .collect();
        self.upload_contents(channel, thread_ts, &files, initial_comment)
            .await
    }

    /// [`Self::upload_files`] for content that is a file on disk or already in memory.
    pub async fn upload_contents(
        &self,
        channel: &str,
        thread_ts: Option<&str>,
        files: &[(UploadContent<'_>, &str, Option<&str>)],
        initial_comment: Option<&str>,
    ) -> Result<Vec<File>, ApiError> {
        let mut ids = Vec::new();
        for (content, name, snippet_type) in files {
            // Shared bytes are sent from the `Arc`, never copied.
            let bytes = match content {
                UploadContent::Path(path) => bytes::Bytes::from(
                    tokio::fs::read(path)
                        .await
                        .map_err(|e| ApiError::Io(e.kind().to_string()))?,
                ),
                UploadContent::Bytes(b) => bytes::Bytes::from_owner(Arc::clone(b)),
            };
            let len = bytes.len().to_string();
            // `snippet_type` makes the file a code snippet of that syntax.
            let mut params = vec![("filename", *name), ("length", len.as_str())];
            if let Some(t) = snippet_type {
                params.push(("snippet_type", t));
            }
            let u: UploadUrl = self
                .call(
                    method::FILES_GET_UPLOAD_URL_EXTERNAL,
                    &params,
                    Priority::User,
                )
                .await?;
            let target = Url::parse(&u.upload_url).map_err(|_| ApiError::ForeignHost)?;
            if !self.cfg.file_hosts.allows(&target) {
                return Err(ApiError::ForeignHost);
            }
            // The upload URL carries its own signature; no credentials are sent.
            let resp = self
                .http
                .post(target)
                .timeout(DOWNLOAD_TIMEOUT)
                .header(USER_AGENT, &self.cfg.user_agent)
                .header(CONTENT_TYPE, "application/octet-stream")
                .body(bytes)
                .send()
                .await
                .map_err(transport)?;
            if !resp.status().is_success() {
                return Err(ApiError::Http {
                    status: resp.status().as_u16(),
                });
            }
            ids.push(serde_json::json!({ "id": u.file_id, "title": name }));
        }
        let files_json = serde_json::Value::Array(ids).to_string();
        let mut params = vec![("files", files_json.as_str()), ("channel_id", channel)];
        if let Some(t) = thread_ts {
            params.push(("thread_ts", t));
        }
        if let Some(c) = initial_comment {
            params.push(("initial_comment", c));
        }
        let done: Completed = self
            .call_write(
                method::FILES_COMPLETE_UPLOAD_EXTERNAL,
                &params,
                Priority::User,
            )
            .await?;
        Ok(done.files)
    }

    /// The web client's clip flow: per file `files.getUploadURL` (with `subtype` for a
    /// clip), a multipart POST of the bytes (field `file`), then one `files.completeUpload`
    /// for all and one `files.share` that posts them as a message. `blocks` is the caption
    /// as `rich_text`. The reply carries the message ts, so no `files.info` poll is needed.
    pub async fn upload_clips(
        &self,
        channel: &str,
        thread_ts: Option<&str>,
        files: &[ClipFile<'_>],
        blocks: Option<&str>,
        client_msg_id: &str,
    ) -> Result<SharedClips, ApiError> {
        let mut done = Vec::new();
        for f in files {
            let bytes = match f.content {
                UploadContent::Path(path) => bytes::Bytes::from(
                    tokio::fs::read(path)
                        .await
                        .map_err(|e| ApiError::Io(e.kind().to_string()))?,
                ),
                UploadContent::Bytes(b) => bytes::Bytes::from_owner(Arc::clone(b)),
            };
            let len = bytes.len().to_string();
            let mut params = vec![("filename", f.name), ("length", len.as_str())];
            if let Some(t) = f.subtype {
                params.push(("subtype", t));
            }
            let u: ClipUploadUrl = self
                .call(method::FILES_GET_UPLOAD_URL, &params, Priority::User)
                .await?;
            let target = Url::parse(&u.upload_url).map_err(|_| ApiError::ForeignHost)?;
            if !self.cfg.file_hosts.allows(&target) {
                return Err(ApiError::ForeignHost);
            }
            // The upload URL carries its own signature; no credentials are sent.
            let part = reqwest::multipart::Part::stream_with_length(
                reqwest::Body::from(bytes.clone()),
                bytes.len() as u64,
            )
            .file_name(f.name.to_string())
            .mime_str(f.mime)
            .map_err(|_| ApiError::Config("bad mime".to_string()))?;
            let resp = self
                .http
                .post(target)
                .timeout(DOWNLOAD_TIMEOUT)
                .header(USER_AGENT, &self.cfg.user_agent)
                .multipart(reqwest::multipart::Form::new().part("file", part))
                .send()
                .await
                .map_err(transport)?;
            if !resp.status().is_success() {
                return Err(ApiError::Http {
                    status: resp.status().as_u16(),
                });
            }
            let mut entry = serde_json::json!({ "id": u.file, "title": f.name });
            if let Some(t) = f.subtype {
                entry["subtype"] = t.into();
            }
            done.push(entry);
        }
        let files_json = serde_json::Value::Array(done.clone()).to_string();
        let _: serde_json::Value = self
            .call_write(
                method::FILES_COMPLETE_UPLOAD,
                &[("files", files_json.as_str())],
                Priority::User,
            )
            .await?;
        let file_ids: Vec<String> = done
            .iter()
            .filter_map(|e| e["id"].as_str().map(str::to_string))
            .collect();
        let joined = file_ids.join(",");
        let mut params = vec![
            ("files", joined.as_str()),
            ("channel", channel),
            ("broadcast", "false"),
            ("client_msg_id", client_msg_id),
            ("unfurl", "[]"),
        ];
        if let Some(t) = thread_ts {
            params.push(("thread_ts", t));
        }
        if let Some(b) = blocks {
            params.push(("blocks", b));
        }
        let shared: FileShared = self
            .call_write(method::FILES_SHARE, &params, Priority::User)
            .await?;
        Ok(SharedClips {
            ts: shared.file_msg_ts,
            file_ids,
        })
    }
}
