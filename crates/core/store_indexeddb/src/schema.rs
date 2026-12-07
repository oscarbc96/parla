//! The database schema: numbered steps, run in order by `onupgradeneeded`.
//!
//! A step only ever adds (a store, an index) or rewrites rows through the
//! upgrade transaction it is given; it never drops a store a released build
//! wrote. The database version is the number of steps, so a build that knows
//! fewer steps than the database has refuses it (`VersionError`, reported as a
//! migration error) instead of reading rows it cannot understand.
//!
//! Version 1 (every key starts with `[provider, workspace]`, so one range wipes
//! or reads a workspace; ranges end at an empty array, which sorts after any
//! string or number):
//!
//! | store | key | indexes |
//! |---|---|---|
//! | `conversations` | `[p, w, id]` | |
//! | `members` | `[p, w, id]` | |
//! | `messages` | `[p, w, conversation, ts_key, ts]` | `shown` (channel window, same key, rows that are not hidden replies), `thread` (`[p, w, conversation, thread_ts, ts_key, ts]`), `files` (same key as the row, rows with files), `file_id` (multi-entry `[p, w, file id]`), `recent` (`[p, w, ts_key, ts, conversation]`); version 2 adds `tokens` (multi-entry over `tok`, entries `[p, w, token, ts_key, ts, conversation]`) and `unindexed` (over `ux`, `[p, w, ts_key, ts, conversation]`, rows left out of `tokens`) |
//! | `gaps` | `[p, w, conversation]`, one row holding the whole list | |
//! | `outbox` | `[p, w, id]` | `created` (`[p, w, created_ms, id]`) |
//! | `drafts` | `[p, w, conversation, thread_ts or ""]` | |
//! | `schedules` | `[p, w, id]` | `due` (`[p, w, post_at, id]`) |
//! | `reminders` | `[p, w, id]` | `due` (`[p, w, none-last flag, due, id]`) |
//! | `emoji` | `[p, w, shortcode]` | `used` (`[p, w, -used_ms, shortcode]`) |
//! | `user_groups` | `[p, w, handle, id]` | |
//! | `local` | `[p, w, kind, name]` (prefs, extras, starred, collapsed, last open) | |

use web_sys::{IdbDatabase, IdbIndexParameters, IdbObjectStoreParameters, IdbTransaction};

use crate::js;

/// What a step may touch: the database and the upgrade transaction.
pub struct Upgrade<'a> {
    pub db: &'a IdbDatabase,
    pub tx: &'a IdbTransaction,
}

impl Upgrade<'_> {
    /// Creates an object store with the inline key path `k`.
    pub fn create_store(&self, name: &str) -> Result<web_sys::IdbObjectStore, store::StoreError> {
        let p = IdbObjectStoreParameters::new();
        p.set_key_path(&"k".into());
        self.db
            .create_object_store_with_optional_parameters(name, &p)
            .map_err(|e| crate::idb::map_js_error(&e))
    }

    /// Creates an index on `store` over the field `path` (rows without the
    /// field are not indexed).
    pub fn create_index(
        &self,
        store: &str,
        name: &str,
        path: &str,
        multi_entry: bool,
    ) -> Result<(), store::StoreError> {
        let p = IdbIndexParameters::new();
        p.set_multi_entry(multi_entry);
        self.tx
            .object_store(store)
            .and_then(|s| s.create_index_with_str_and_optional_parameters(name, path, &p))
            .map(drop)
            .map_err(|e| crate::idb::map_js_error(&e))
    }
}

/// One migration step.
pub type Step = fn(&Upgrade<'_>) -> Result<(), store::StoreError>;

/// The steps of this build; the database version is their number.
pub const STEPS: &[Step] = &[v1, v2];

pub(crate) const V1_STORES: &[&str] = &[
    "conversations",
    "members",
    "messages",
    "gaps",
    "outbox",
    "drafts",
    "schedules",
    "reminders",
    "emoji",
    "user_groups",
    "local",
];

fn v1(u: &Upgrade<'_>) -> Result<(), store::StoreError> {
    for s in V1_STORES {
        u.create_store(s)?;
    }
    // Messages: every hot read is a range of one of these (see the table above).
    u.create_index("messages", js::IX_SHOWN, js::F_SHOWN, false)?;
    u.create_index("messages", js::IX_THREAD, js::F_THREAD, false)?;
    u.create_index("messages", js::IX_FILES, js::F_FILES, false)?;
    u.create_index("messages", js::IX_FILE_ID, js::F_FILE_ID, true)?;
    u.create_index("messages", js::IX_RECENT, js::F_RECENT, false)?;
    u.create_index("outbox", js::IX_CREATED, js::F_ORDER, false)?;
    u.create_index("schedules", js::IX_DUE, js::F_ORDER, false)?;
    u.create_index("reminders", js::IX_DUE, js::F_ORDER, false)?;
    u.create_index("emoji", js::IX_USED, js::F_ORDER, false)?;
    Ok(())
}

/// Version 2: the token index of the message search. Version 1 was never
/// written by a released build (the store is not wired into an app yet), so
/// there are no rows to back-fill.
fn v2(u: &Upgrade<'_>) -> Result<(), store::StoreError> {
    u.create_index("messages", js::IX_TOKENS, js::F_TOKENS, true)?;
    u.create_index("messages", js::IX_UNINDEXED, js::F_UNINDEXED, false)?;
    Ok(())
}
