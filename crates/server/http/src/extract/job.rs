//! The `file_text` job (class `text`): reads a stored file and records its
//! text. Nothing here runs inside a database transaction. The blob is read
//! first, the extraction runs through the process's [`Extractor`] (a child
//! process of the server binary, or in process for library users), and only
//! the result is written. The class runs one job at a time and a job never
//! waits for anything but its own extraction.

use std::sync::Arc;

use futures_util::StreamExt;
use parla_server_ext::OrgContext;
use serde_json::Value;

use super::isolate::Extractor;
pub use super::isolate::{BUDGET, TestHook, set_test_hook};
use super::{Extracted, MAX_INPUT_BYTES, Skip};
use crate::blob::{BlobError, BlobStore, read_bounded};
use crate::state::AppState;
use crate::store::{
    self, BACKFILL_BATCH, KIND_FILE_TEXT, Storage, StoreError, TextOutcome, TextStart, TextTarget,
    files_of, sql,
};

type Org = OrgContext<dyn Storage>;

async fn first_bytes(blobs: &dyn BlobStore, key: &str, n: u64) -> Result<Vec<u8>, BlobError> {
    let r = blobs.get(key, Some((0, n))).await?;
    let mut out = Vec::new();
    let mut body = r.body;
    while let Some(c) = body.next().await {
        out.extend_from_slice(&c?);
    }
    Ok(out)
}

/// What a file's bytes give, within the budget.
async fn read_text(
    blobs: &dyn BlobStore,
    extractor: &dyn Extractor,
    t: &TextTarget,
) -> Result<TextOutcome, StoreError> {
    if t.size > MAX_INPUT_BYTES {
        return Ok(TextOutcome::NotIndexable);
    }
    if t.mime == "application/octet-stream" {
        // Unknown bytes hold text only as UTF-16 with a byte order mark.
        match first_bytes(blobs, &t.sha256, 2).await {
            Ok(h) if h == [0xFF, 0xFE] || h == [0xFE, 0xFF] => {}
            Ok(_) | Err(BlobError::NotFound | BlobError::Uncertain) => {
                return Ok(TextOutcome::NotIndexable);
            }
            Err(e) => return Err(StoreError::Internal(format!("blob: {e}"))),
        }
    }
    let bytes = match read_bounded(blobs, &t.sha256, MAX_INPUT_BYTES).await {
        Ok(b) => b,
        Err(BlobError::NotFound | BlobError::Uncertain | BlobError::TooLarge) => {
            return Ok(TextOutcome::NotIndexable);
        }
        Err(e) => return Err(StoreError::Internal(format!("blob: {e}"))),
    };
    match extractor
        .extract(bytes, t.mime.clone(), t.name.clone())
        .await
    {
        Ok(x) => Ok(outcome(x)),
        // The extractor is busy or could not start: try the job again later.
        Err(Skip::Retry) => Err(StoreError::Internal(
            "extraction is not available now".into(),
        )),
        // A skip, a crash or a timeout: the file is not indexable.
        Err(_) => Ok(TextOutcome::NotIndexable),
    }
}

fn outcome(x: Extracted) -> TextOutcome {
    TextOutcome::Indexed {
        excerpt: x.excerpt(),
        pages: x.pages,
        text: x.text,
    }
}

/// Runs one `file_text` job.
pub async fn run(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let id = payload["id"].as_str().unwrap_or_default().to_owned();
    let backfill = payload["b"].as_bool() == Some(true);
    let id2 = id.clone();
    let Some(target) =
        store::blocking(&org.storage, move |s| sql(s).file_text_target(&id2)).await?
    else {
        return Ok(());
    };
    // The marker is committed before the file is read: if the reading takes
    // the process down, the next start finds it (see `file_text_begin`).
    let id3 = id.clone();
    let start = st
        .commit(org, move |s| sql(s).file_text_begin(&id3))
        .await?
        .value;
    if start == TextStart::Read {
        let blobs = store::blocking(&org.storage, |s| files_of(s)?.blobs()).await?;
        let extractor = st.jobs.extractor();
        match read_text(&*blobs, &*extractor, &target).await {
            Ok(out) => {
                let id4 = id.clone();
                st.commit(org, move |s| sql(s).file_text_record(&id4, &out))
                    .await?;
            }
            Err(e) => {
                // Not the file's doing: the retry is not counted against it.
                let id4 = id.clone();
                let _ =
                    store::blocking(&org.storage, move |s| sql(s).file_text_abandon(&id4)).await;
                return Err(e);
            }
        }
    }
    if backfill {
        // The queue this batch came from is running dry: queue the next.
        let left = store::blocking(&org.storage, |s| sql(s).jobs_of_kind(KIND_FILE_TEXT)).await?;
        if left <= 1 {
            queue_batch(st, org).await?;
        }
    }
    Ok(())
}

/// Queues one bounded batch of files nobody has read yet, unless a batch is
/// still waiting.
pub async fn queue_batch(st: &Arc<AppState>, org: &Org) -> store::Result<()> {
    let waiting = store::blocking(&org.storage, |s| sql(s).jobs_of_kind(KIND_FILE_TEXT)).await?;
    if waiting >= BACKFILL_BATCH / 2 {
        return Ok(());
    }
    let now = st.clock.now_us();
    let n = st
        .commit(org, move |s| sql(s).file_text_backfill(now, BACKFILL_BATCH))
        .await?
        .value;
    if n > 0 {
        st.jobs.wake_kind(&org.org_id, store::KIND_FILE_TEXT);
    }
    Ok(())
}
