//! Forward-only migrations tracked in `PRAGMA user_version`.
//! (`rusqlite_migration` 2.7 pins rusqlite 0.41, which cannot coexist with 0.42.)

use rusqlite::Connection;
use store::StoreError;

const WORKSPACE: &[&str] = &[
    include_str!("../migrations/workspace/0001_init.sql"),
    include_str!("../migrations/workspace/0002_fts.sql"),
    include_str!("../migrations/workspace/0003_group_participants.sql"),
    include_str!("../migrations/workspace/0004_m3.sql"),
    include_str!("../migrations/workspace/0005_topic.sql"),
    include_str!("../migrations/workspace/0006_draft_spans.sql"),
    include_str!("../migrations/workspace/0007_notify_prefs.sql"),
    include_str!("../migrations/workspace/0008_local_reminders.sql"),
    include_str!("../migrations/workspace/0009_reminder_fired.sql"),
    include_str!("../migrations/workspace/0010_reminder_interval.sql"),
    include_str!("../migrations/workspace/0011_open_flag_fts_when.sql"),
    include_str!("../migrations/workspace/0012_drop_emoji_uses.sql"),
    include_str!("../migrations/workspace/0013_local_starred.sql"),
    include_str!("../migrations/workspace/0014_draft_edited_sidebar_collapsed.sql"),
    include_str!("../migrations/workspace/0015_reminder_link.sql"),
    include_str!("../migrations/workspace/0016_member_title_tz.sql"),
    include_str!("../migrations/workspace/0017_user_groups.sql"),
    include_str!("../migrations/workspace/0018_messages_files.sql"),
    include_str!("../migrations/workspace/0019_notify_extras.sql"),
    include_str!("../migrations/workspace/0020_purpose.sql"),
    include_str!("../migrations/workspace/0021_member_avatar.sql"),
    include_str!("../migrations/workspace/0022_opened.sql"),
    include_str!("../migrations/workspace/0023_messages_ts.sql"),
    include_str!("../migrations/workspace/0024_embeddings.sql"),
    include_str!("../migrations/workspace/0025_embeddings_state.sql"),
    include_str!("../migrations/workspace/0026_message_files.sql"),
    include_str!("../migrations/workspace/0027_thread_mentions.sql"),
    include_str!("../migrations/workspace/0028_last_open.sql"),
    include_str!("../migrations/workspace/0029_message_notice.sql"),
    include_str!("../migrations/workspace/0030_external.sql"),
    include_str!("../migrations/workspace/0031_user_group_description.sql"),
    include_str!("../migrations/workspace/0032_recent_searches.sql"),
    include_str!("../migrations/workspace/0033_drafts_synced.sql"),
    include_str!("../migrations/workspace/0034_local_previews_collapsed.sql"),
];

const APP: &[&str] = &[
    include_str!("../migrations/app/0001_init.sql"),
    include_str!("../migrations/app/0002_plugins.sql"),
    include_str!("../migrations/app/0003_plugin_files.sql"),
];

pub(crate) fn migrate_workspace(conn: &mut Connection) -> Result<(), StoreError> {
    migrate(conn, WORKSPACE)
}

pub(crate) fn migrate_app(conn: &mut Connection) -> Result<(), StoreError> {
    migrate(conn, APP)
}

fn migrate(conn: &mut Connection, set: &[&str]) -> Result<(), StoreError> {
    let err = |e: rusqlite::Error| match crate::err::open_error(e) {
        StoreError::Other(m) => StoreError::Migration(m),
        unreadable => unreadable,
    };
    let current: usize = conn
        .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map_err(err)? as usize;
    if current > set.len() {
        return Err(StoreError::Migration(format!(
            "database version {current} is newer than this build ({})",
            set.len()
        )));
    }
    for (i, sql) in set.iter().enumerate().skip(current) {
        let tx = conn.transaction().map_err(err)?;
        tx.execute_batch(sql).map_err(err)?;
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))
            .map_err(err)?;
        tx.commit().map_err(err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_files_backfills_existing_rows() {
        let mut conn = Connection::open_in_memory().unwrap();
        // A store as 0.x left it: version 25, messages holding files.
        for (i, sql) in WORKSPACE.iter().take(25).enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.execute_batch(&format!("PRAGMA user_version = {}", i + 1))
                .unwrap();
        }
        for (ts, files) in [
            ("1.000001", Some(r#"[{"id":"F1"},{"id":"F2"}]"#)),
            ("2.000001", Some(r#"[{"id":"F1"}]"#)),
            ("3.000001", None),
        ] {
            conn.execute(
                "INSERT INTO messages (conversation_id, ts, ts_key, text, plain, files) \
                 VALUES ('C1', ?1, 0, '', '', ?2)",
                rusqlite::params![ts, files.map(|f| f.as_bytes().to_vec())],
            )
            .unwrap();
        }
        migrate_workspace(&mut conn).unwrap();
        let got: Vec<(String, String)> = conn
            .prepare("SELECT file_id, ts FROM message_files ORDER BY file_id, ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let want = [("F1", "1.000001"), ("F1", "2.000001"), ("F2", "1.000001")]
            .map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(got, want);
    }
}
