//! The `list_import` job (class `heavy`): makes a list from an uploaded CSV
//! file that was too large to import while the request waited. The file is
//! read and parsed outside any transaction; the list and its rows are one
//! write. A file that cannot be imported ends the job with the reason for the
//! person who asked; only a failure of the storage itself is tried again.

use std::sync::Arc;

use parla_server_ext::OrgContext;
use serde_json::Value;

use crate::blob::{BlobError, read_bounded};
use crate::state::AppState;
use crate::store::{
    self, CSV_MAX_BYTES, Storage, StoreError, csv_parse as parse_csv, files_of, sql,
};

type Org = OrgContext<dyn Storage>;

/// The bytes of the blob `sha`, at most the import limit.
pub async fn read_file(org: &Org, sha: &str) -> store::Result<Vec<u8>> {
    let blobs = store::blocking(&org.storage, |s| files_of(s)?.blobs()).await?;
    read_bounded(&*blobs, sha, CSV_MAX_BYTES)
        .await
        .map_err(|e| match e {
            BlobError::NotFound | BlobError::Uncertain => StoreError::NotFound("file".into()),
            BlobError::TooLarge => {
                StoreError::TooLarge(format!("a file to import is at most {CSV_MAX_BYTES} bytes"))
            }
            other => StoreError::Internal(format!("blob: {other}")),
        })
}

/// A refusal that retrying cannot change.
fn final_error(e: &StoreError) -> bool {
    !matches!(e, StoreError::Internal(_) | StoreError::Gone(_))
}

/// Runs one `list_import` job.
pub async fn run(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let id = payload["import"].as_str().unwrap_or_default().to_owned();
    let id2 = id.clone();
    let Some(spec) = st
        .commit(org, move |s| sql(s).list_import_begin(&id2))
        .await?
        .value
    else {
        return Ok(());
    };
    match import(st, org, &id, &spec).await {
        Ok(()) => Ok(()),
        Err(e) if final_error(&e) => {
            let why = e.to_string();
            let id2 = id.clone();
            st.commit(org, move |s| sql(s).list_import_fail(&id2, &why))
                .await?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

async fn import(st: &Arc<AppState>, org: &Org, id: &str, spec: &Value) -> store::Result<()> {
    let text = |k: &str| spec[k].as_str().unwrap_or_default().to_owned();
    let (ws, user, file) = (text("workspace"), text("creator"), text("file"));
    let (title, conv) = (
        text("title"),
        spec["conversation"].as_str().map(str::to_owned),
    );
    let mapping = (!spec["columns"].is_null()).then(|| spec["columns"].clone());
    let (w, u, f) = (ws.clone(), user.clone(), file);
    let (sha, _) =
        store::blocking(&org.storage, move |s| sql(s).list_csv_source(&w, &u, &f)).await?;
    let bytes = read_file(org, &sha).await?;
    let table = tokio::task::spawn_blocking(move || parse_csv(&bytes))
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))??;
    let id = id.to_owned();
    st.commit(org, move |s| {
        sql(s).import_list_csv(
            &ws,
            &user,
            &title,
            conv.as_deref(),
            &table,
            mapping.as_ref(),
            Some(&id),
        )
    })
    .await?;
    Ok(())
}
