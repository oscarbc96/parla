//! The `export` job of the scheduler: runs an export of the admin or member
//! endpoints and records the outcome in `export_jobs`.

use std::sync::Arc;

use crate::store::db::{OptionalExtension, params};
use parla_server_ext::{Actor, OrgContext, Outcome};
use serde_json::{Value, json};

use super::ExportOptions;
use crate::auth::templates;
use crate::auth::tokens::{random_token, sha256_hex};
use crate::state::AppState;
use crate::store::{self, Storage, StoreError, export_action, sql};

pub use server_base::archive::job::KIND;
/// A finished archive is kept this long.
/// How long the link in the "export ready" mail works.
pub const MAIL_LINK_MINUTES: u64 = 60;
pub const KEEP_US: u64 = 7 * 24 * 3_600_000_000;
/// Largest archive of a member's own export and of an administrator's.
pub const MEMBER_MAX_BYTES: u64 = 1 << 30;
pub const ADMIN_MAX_BYTES: u64 = 256 << 30;

type Org = OrgContext<dyn Storage>;

/// A finished archive's `export_jobs.path` is `archive:<key>`: the key of an
/// archive in the blob store's archive space, which no file shares.
pub const ARCHIVE_PREFIX: &str = "archive:";

/// Removes archives named by `export_jobs.path` values. Called after the
/// rows are gone and committed, never inside a transaction: a slow or failing
/// blob store must not hold the writer.
pub(crate) fn remove_archives(blobs: Option<&dyn parla_server_ext::BlobStore>, paths: &[String]) {
    for path in paths {
        if let (Some(key), Some(b)) = (path.strip_prefix(ARCHIVE_PREFIX), blobs) {
            let _ = b.delete_archive(key);
        }
    }
}

/// A name for a new archive: 64 random hex digits.
fn new_archive_key() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub async fn run(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let id = payload["id"].as_str().unwrap_or_default().to_owned();
    let now = st.clock.now_us();
    let id2 = id.clone();
    let blobs = store::files_of(&*org.storage).and_then(|f| f.blobs()).ok();
    let blobs2 = blobs.clone();
    // Claim: only a queued or interrupted export runs; expired archives go.
    let row = store::blocking(&org.storage, move |s| {
        sql(s)
            .write(|t| {
                let old: Vec<(String, Option<String>)> = {
                    let mut q = t.conn.prepare(
                        "SELECT id, path FROM export_jobs WHERE state IN ('done','failed') AND finished < ?1
                           AND schedule IS NULL",
                    )?;
                    q.query_map([now.saturating_sub(KEEP_US) as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                        .collect::<Result<_, _>>()?
                };
                let mut gone: Vec<String> = vec![];
                for (oid, path) in old {
                    gone.extend(path);
                    t.conn.execute("DELETE FROM export_jobs WHERE id = ?1", [oid])?;
                }
                let r: Option<(String, String, String, Option<String>)> = {
                    let mut q = t
                        .conn
                        .prepare("SELECT scope, options_json, state, schedule FROM export_jobs WHERE id = ?1")?;
                    let mut rows = q.query([&id2])?;
                    match rows.next()? {
                        Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        None => None,
                    }
                };
                if let Some((_, _, st, _)) = &r
                    && st != "done"
                    && st != "failed"
                {
                    t.conn
                        .execute("UPDATE export_jobs SET state = 'running' WHERE id = ?1", [&id2])?;
                }
                Ok((r, gone))
            })
            .map(|c| c.value)
    })
    .await?;
    let (row, gone) = row;
    if !gone.is_empty() {
        // The rows are committed; the blobs go outside the transaction.
        let _ = store::blocking(&org.storage, move |_| {
            remove_archives(blobs2.as_deref(), &gone);
        })
        .await;
    }
    let Some((scope, options, state, schedule)) = row else {
        return Ok(());
    };
    if state == "done" || state == "failed" {
        return Ok(());
    }
    let opts: ExportOptions = serde_json::from_str(&options).unwrap_or_default();
    let max = if scope == "member" {
        MEMBER_MAX_BYTES
    } else {
        ADMIN_MAX_BYTES
    };
    // The tar is produced and uploaded at the same time: no scratch file.
    let result = match &blobs {
        Some(b) => super::export::export_to_blob(
            org.storage.clone(),
            opts,
            b.clone(),
            new_archive_key(),
            max,
        )
        .await
        .map(|(_manifest, put)| (put.size, format!("{ARCHIVE_PREFIX}{}", put.key)))
        .map_err(|e| format!("storing the archive: {e}")),
        None => Err("no blob store for the archive".to_owned()),
    };
    let done_at = st.clock.now_us();
    let (state, size, err, path) = match &result {
        Ok((n, key)) => ("done", Some(*n as i64), None, Some(key.clone())),
        Err(e) => (
            "failed",
            None,
            Some(e.chars().take(300).collect::<String>()),
            None,
        ),
    };
    let (state, err2) = (state.to_owned(), err);
    // A finished export is announced by mail when a mailer is configured: the
    // link in it works once, for MAIL_LINK_MINUTES. The message is queued in
    // the write that marks the export done, so whoever sees `done` finds the
    // mail queued (and a failed commit queues none).
    let mailer = st.auth.mailer();
    let secret = (state == "done" && mailer.enabled()).then(|| random_token(32));
    let hash = secret.as_ref().map(|s| sha256_hex(s));
    let expires = done_at + MAIL_LINK_MINUTES * 60 * 1_000_000;
    let to: Option<String> = if hash.is_some() {
        let id4 = id.clone();
        store::blocking(&org.storage, move |s| {
            sql(s).read(|c| {
                Ok(c.query_row(
                    "SELECT u.email FROM export_jobs j JOIN users u ON u.id = j.requester WHERE j.id = ?1",
                    [&id4],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
            })
        })
        .await
        .map_err(|e: StoreError| e)?
    } else {
        None
    };
    let mail = match (&to, &secret) {
        (Some(to), Some(secret)) => {
            let url = format!(
                "{}/v1/exports/download/{secret}",
                st.public_url(&org.org_id)
            );
            let l = crate::lang::for_mail(st, org, None, Some(to)).await;
            Some(templates::export_ready(l, &url, MAIL_LINK_MINUTES).to(to.clone()))
        }
        _ => None,
    };
    let (org_id, mailer2) = (org.org_id.clone(), mailer.clone());
    let record = |name: &str| export_action(name, Actor::System, &id, &scope, schedule.as_deref());
    let mut completed = record("export.completed");
    if state == "failed" {
        completed.outcome = Outcome::Failed;
    }
    let mailed = mail.is_some().then(|| {
        let mut a = record("export.linked");
        a.ids.insert("via".into(), "mail".into());
        a
    });
    let id = id.clone();
    st.commit(org, move |s| {
        sql(s).write(|t| {
            t.conn.execute(
                "UPDATE export_jobs SET state = ?2, finished = ?3, size = ?4, error = ?5, path = ?6,
                   link_hash = COALESCE(?7, link_hash), link_expires = CASE WHEN ?7 IS NULL THEN link_expires ELSE ?8 END
                 WHERE id = ?1",
                params![id, state, done_at as i64, size, err2, path, hash, expires as i64],
            )?;
            t.record_export(completed)?;
            if let Some(mailed) = mailed {
                t.record_export(mailed)?;
            }
            if let Some(mail) = mail {
                // A message that cannot be queued does not undo the export.
                match mailer2.queue_payload(&org_id, &mail) {
                    Ok(Some(payload)) => {
                        store::enqueue_job_in(t.conn, crate::auth::smtp::KIND_MAIL, t.now, &payload, None)?;
                        t.arm_job();
                    }
                    Ok(None) => {
                        let _ = mailer2.send_in(&org_id, mail);
                    }
                    Err(_) => {}
                }
            }
            Ok(())
        })
    })
    .await
    .map_err(|e: StoreError| e)?;
    let _ = json!(null);
    Ok(())
}

/// The `export_schedule` job: queues the scheduled export and removes the
/// archives of results beyond the schedule's retention.
pub async fn run_schedule(st: &Arc<AppState>, org: &Org, payload: &Value) -> store::Result<()> {
    let id = payload["schedule"].as_str().unwrap_or_default().to_owned();
    let fired = st
        .commit(org, move |s| sql(s).fire_export_schedule(&id))
        .await?
        .value;
    if fired.export.is_some() {
        st.jobs.wake_kind(&org.org_id, KIND);
    }
    let blobs = store::files_of(&*org.storage).and_then(|f| f.blobs()).ok();
    remove_archives(blobs.as_deref(), &fired.removed);
    Ok(())
}
