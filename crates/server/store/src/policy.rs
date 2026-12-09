//! What the storage layer needs to judge an edit or delete by a user of a
//! given role under the default settings.

use crate::{Perms, compute_policies};

/// The edit and delete rights of a user with `role` under the default
/// settings.
pub fn perms_for(role: &str) -> Perms {
    let p = compute_policies(role, &serde_json::Value::Null, None);
    Perms {
        edit_window_us: p.edit_window_s.map(|s| s * 1_000_000),
        delete_own: p.delete_own.unwrap_or(true),
        edit_own: true,
        can_edit_any: false,
        can_delete_any: p.can("delete_any"),
        can_broadcast: p.can("use_broadcast"),
        live: None,
    }
}
